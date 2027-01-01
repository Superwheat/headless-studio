//! The bridge thread: owns the receive pipe and serves `renium-ipc` v2.
//!
//! It starts after the loader lock is released, reads the manifest once and installs the
//! Luau driver before the engine creates its first VM. Frames are decoded in place from the
//! receive buffer. Engine work is queued to the session that serves it; replies from engine
//! threads and from this thread share one locked transmit path.
use crate::luau::{self, Edit, Job, Raw, Value};
use crate::trace::{self, line};
use crate::{qt, service};
use renium_ipc::patience::{self, Patience};
use renium_ipc::{
    Error, Frame, Hello, MAX_PAYLOAD, Message, PlayMode, PlayState, ScriptWindow, decode_body,
    encode,
};
use serde_json::json;
use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::*};
use std::time::Instant;

pub mod code {
    pub const MANIFEST: u32 = 0xE0B1_0010;
    pub const HELLO: u32 = 0xE0B1_0011;
    pub const PIPE: u32 = 0xE0B1_0012;
    pub const UNSUPPORTED: u32 = 0xE0B1_0013;
    pub const LUAU: u32 = 0xE0B1_0014;
    /// A request the engine refused; the session continues.
    pub const REQUEST: u32 = 0xE0B1_0015;
    pub const QT: u32 = 0xE0B1_0016;
    pub const D3D: u32 = 0xE0B1_0017;
    /// Studio's own start failed; the detail is its text.
    pub const START: u32 = 0xE0B1_0018;
    /// Studio's main thread stopped for good while Studio started; the detail is its threads.
    pub const STUCK: u32 = 0xE0B1_0019;
    /// The engine had a fault, by which it may end; the detail says where.
    pub const CRASHED: u32 = 0xE0B1_001A;
    /// The system makes no windows for Studio.
    pub const WINDOWS: u32 = 0xE0B1_001B;
}

/// Capabilities this build serves.
pub const CAPABILITIES: u64 = Hello::EDIT
    | Hello::DXGI
    | Hello::PLAY
    | Hello::MULTI_CLIENT
    | Hello::PLUGINS
    | Hello::CLOUD
    | Hello::RIBBON
    | Hello::VIEWPORT;

#[derive(serde::Deserialize)]
struct Manifest {
    version: String,
    exe_sha256: String,
    luau: luau::Rules,
    render: crate::frame::Rules,
    #[serde(default)]
    auth: crate::signin::Rules,
    #[serde(default)]
    net: crate::net::Rules,
    #[serde(default)]
    widgets: crate::message_box::Rules,
}

fn read_manifest() -> Result<(Manifest, [u8; 32]), String> {
    let path = crate::LAUNCH
        .get()
        .and_then(|l| l.manifest.clone())
        .ok_or("RENIUM_MANIFEST_PATH is not set")?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))?;
    let hex = m.exe_sha256.as_bytes();
    if hex.len() != 64 {
        return Err("exe_sha256 is not 64 hex digits".into());
    }
    let mut digest = [0u8; 32];
    for (i, pair) in hex.chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        digest[i] = u8::from_str_radix(text, 16).map_err(|e| e.to_string())?;
    }
    Ok((m, digest))
}

const INITIAL_IPC_BUF: usize = 64 * 1024;

struct Tx {
    file: File,
    out: Vec<u8>,
}

static TX: Mutex<Option<Tx>> = Mutex::new(None);

/// Encode and write one frame. Callable from any thread once the pipe is open.
pub fn send(frame: &Frame<'_>) -> Result<(), String> {
    let mut guard = TX.lock().map_err(|_| "transmit lock poisoned")?;
    let tx = guard.as_mut().ok_or("pipe not open")?;
    // Fails when the frontend is gone, which `run` sees as well and saves the place for.
    let mut write = |bytes: &[u8]| {
        let _ = tx.file.write_all(bytes);
        Ok(())
    };
    match encode(frame, &mut tx.out) {
        Ok(bytes) => return write(bytes),
        Err(Error::BufferTooSmall | Error::TooLarge) => {}
        Err(e) => return Err(format!("{e:?}")),
    }
    // Both script reads and property snapshots can contain an entire large Source.
    // Keep the transmit lock across all parts and leave room for their envelope.
    let body = renium_ipc::encode_body(frame).map_err(|e| format!("{e:?}"))?;
    if body.len() <= MAX_PAYLOAD {
        write(&(body.len() as u32).to_le_bytes())?;
        return write(&body);
    }
    let mut parts = body.chunks(tx.out.len() - 64);
    while let Some(bytes) = parts.next() {
        let part = Frame {
            message: Message::ReplyPart {
                bytes,
                last: parts.len() == 0,
            },
            ..*frame
        };
        write(encode(&part, &mut tx.out).map_err(|e| format!("{e:?}"))?)?;
    }
    Ok(())
}

struct Rx {
    file: File,
    buf: Vec<u8>,
    pos: usize,
    filled: usize,
}

impl Rx {
    fn next(&mut self) -> Result<Frame<'_>, String> {
        let len = loop {
            let input = &self.buf[self.pos..self.filled];
            if let Some(header) = input.first_chunk::<4>() {
                let len = u32::from_le_bytes(*header) as usize;
                if input.len() >= 4 + len {
                    break len;
                }
            }
            if self.pos != 0 {
                self.buf.copy_within(self.pos..self.filled, 0);
                self.filled -= self.pos;
                self.pos = 0;
            }
            // The frame may have contained a whole script. Keep only the usual buffer
            // while waiting for the next command, and never discard a partial frame.
            if self.filled == 0 && self.buf.len() > INITIAL_IPC_BUF {
                self.buf = vec![0; INITIAL_IPC_BUF];
            }
            if self.filled == self.buf.len() {
                self.buf.resize(self.buf.len() * 2, 0);
            }
            let n = self
                .file
                .read(&mut self.buf[self.filled..])
                .map_err(|e| format!("pipe read: {e}"))?;
            if n == 0 {
                return Err("frontend closed the pipe".into());
            }
            self.filled += n;
        };
        let start = self.pos + 4;
        self.pos = start + len;
        decode_body(&self.buf[start..self.pos]).map_err(|e| format!("malformed frame: {e:?}"))
    }
}

pub(crate) fn reply(request: u64, message: Message<'_>) -> Result<(), String> {
    send(&Frame {
        request,
        document: 0,
        revision: 0,
        message,
    })
}

/// Whether nobody holds the other end of the pipe `rx` any more.
fn frontend_gone(rx: usize) -> bool {
    use std::ptr::null_mut;
    // SAFETY: the read end of the inherited pipe; it only asks how much waits there.
    let there = unsafe {
        windows_sys::Win32::System::Pipes::PeekNamedPipe(
            rx as _,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    there == 0
}

/// Nobody uses this engine any more, and it only has to come to its last save.
static LEFT: AtomicBool = AtomicBool::new(false);

pub(crate) fn left() -> bool {
    LEFT.load(Relaxed)
}

/// Nobody is there to answer whether a script that runs without end is to stop.
fn leave() {
    LEFT.store(true, Relaxed);
    crate::message_box::about(crate::message_box::About::Ended);
}

/// End this process once the driver has been gone for longer than `orphaned` takes: its worker can hang
/// in what it was asked last.
fn follow_driver(driver: usize) {
    use std::time::Duration;
    use windows_sys::Win32::System::Threading::{
        INFINITE, RegisterWaitForSingleObject, WT_EXECUTEONLYONCE,
    };
    unsafe extern "system" fn gone(_: *mut std::ffi::c_void, _: bool) {
        std::thread::spawn(|| {
            leave();
            let mut patience = Patience::new(Duration::from_secs(120), patience::own());
            while !patience.over(patience::own) {
                std::thread::sleep(Duration::from_secs(1));
            }
            trace::fault(code::PIPE, "the driver is gone and the worker hangs")
        });
    }
    let mut wait = std::ptr::null_mut();
    // SAFETY: the inherited handle, which stays open as long as this process.
    let waits = unsafe {
        let once = WT_EXECUTEONLYONCE;
        let none = std::ptr::null();
        RegisterWaitForSingleObject(&mut wait, driver as _, Some(gone), none, INFINITE, once)
    };
    if waits == 0 {
        line(format_args!(
            "cannot wait for the driver's end: {}",
            std::io::Error::last_os_error()
        ));
    }
}

pub fn run(main: u32, init: crate::InitTerm) {
    let launch = crate::LAUNCH.get().expect("attach sets launch");
    let (mut manifest, release) = match read_manifest() {
        Ok(m) => m,
        // Who started this has closed again and taken its folder along. For a test the editor could still
        // read it.
        Err(e) if frontend_gone(launch.rx) || qt::test_process() => trace::fault(code::PIPE, &e),
        Err(e) => trace::fault(code::MANIFEST, &e),
    };
    // SAFETY: GetModuleHandleW(null) is the host image, mapped for the process lifetime.
    let host =
        unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) };
    crate::net::install(host as usize, &manifest.net);
    crate::signin::guard(host as usize, &manifest.auth);
    // This thread started before thread_start knew the allocator. Share its startup pages
    // and let the workers started by prewarm share theirs too.
    if crate::headless::no_shell() {
        crate::holes::collect();
        follow_driver(launch.parent);
    }
    crate::d3d::prewarm();
    if let Err(e) = luau::install(host as usize, &manifest.luau, release) {
        trace::fault(code::LUAU, &e);
    }
    #[cfg(feature = "oracle")]
    luau::oracle::start();
    crate::fixed::identify(
        host as usize,
        &manifest.exe_sha256,
        std::mem::take(&mut manifest.render.fixed),
    );
    if crate::headless::no_shell() {
        crate::patch::source::install(host as usize, manifest.render.shared_hulls);
        crate::sound::samples::install(host as usize, manifest.render.samples);
        crate::sound::vorbis::install(host as usize, manifest.render.vorbis);
        cache_zstd_features(host as usize);
        crate::headless::install_join_tasks(host as usize, manifest.render.join_tasks);
        crate::shared::install(host as usize, manifest.render.shared_strings);
        if crate::speed::Speed::LayoutOwner.on() {
            crate::headless::install_layout_owner(host as usize, &manifest.render);
        }
        if crate::speed::Speed::ReferenceProperties.on() {
            crate::headless::install_reference_properties(
                host as usize,
                manifest.render.reference_properties,
            );
        }
        if crate::launch::test_server() && crate::speed::Speed::InstanceCasts.on() {
            crate::headless::install_instance_casts(host as usize, manifest.render.instance_casts);
        }
        crate::headless::install_terrain_join(host as usize, &manifest.render);
        if crate::speed::Speed::FitFont.on() && crate::speed::Speed::FitRuns.on() {
            crate::headless::install_runs(host as usize, manifest.render.fit_runs);
        }
        if crate::speed::Speed::Shaping.on() {
            crate::shaping::install(host as usize, manifest.render.shaping);
        }
        if !crate::headless::tested() {
            if crate::speed::Speed::PlaceNumbers.on() {
                install_numbers(host as usize, manifest.render.place_numbers);
            }
            if crate::speed::Speed::MipLevels.on() {
                crate::headless::install_mip_levels(host as usize, manifest.render.mip_levels);
            }
            if crate::speed::Speed::TerrainWrite.on() {
                crate::headless::install_terrain_write(
                    host as usize,
                    manifest.render.terrain_write,
                );
            }
        }
    }
    crate::headless::install_style_parts(host as usize, manifest.render.style_parts);
    crate::headless::install_cut_rows(host as usize, manifest.render.cut_rows);
    luau::thread_classes(host as usize, &manifest.luau);
    crate::frame::install(host as usize, &manifest.render);
    crate::signin::install(host as usize, &manifest.auth);
    crate::message_box::install(host as usize, &manifest.widgets);
    if let Some(store) = manifest.widgets.name_store {
        let _ = crate::studio_settings::NAME_STORE.set(store);
    }
    crate::stacks::hear_faults();
    // Studio can now run its initializers. Hello and Open may depend on it.
    let _ = crate::INITIALIZERS.set(init);
    // SAFETY: inherited pipe ends owned by this module from here on.
    let mut rx = unsafe {
        *TX.lock().unwrap() = Some(Tx {
            file: File::from_raw_handle(launch.tx as _),
            out: vec![0; INITIAL_IPC_BUF],
        });
        Rx {
            file: File::from_raw_handle(launch.rx as _),
            buf: vec![0; INITIAL_IPC_BUF],
            pos: 0,
            filled: 0,
        }
    };
    line(format_args!(
        "release {}, waiting for Hello",
        manifest.version
    ));
    let frame = rx.next().unwrap_or_else(|e| trace::fault(code::PIPE, &e));
    let ours = Hello {
        version: renium_ipc::VERSION,
        capabilities: CAPABILITIES,
        release_sha256: release,
    };
    let Message::Hello(theirs) = &frame.message else {
        trace::fault(code::HELLO, "first frame is not Hello");
    };
    let required = theirs.capabilities;
    if let Err(e) = ours.negotiate(theirs, required) {
        trace::fault(code::HELLO, &format!("Hello rejected: {e:?}"));
    }
    let request = frame.request;
    reply(request, Message::Hello(ours)).unwrap_or_else(|e| trace::fault(code::PIPE, &e));
    line(format_args!("Hello accepted, capabilities {required:#x}"));
    crate::stacks::watch_start(main);
    crate::launch::start_players();
    let mut sources: Vec<(u64, String)> = Vec::new();
    let mut asset_data = Vec::new();
    loop {
        let mut frame = rx.next().unwrap_or_else(|e| orphaned(&e));
        // Client sends all prefixes and the command in one synchronous call.
        if let Message::AssetDataChunk(data) = frame.message {
            sources.clear();
            asset_data.extend_from_slice(data);
            continue;
        }
        if let Message::ScriptSourceChunk { id, source } = frame.message {
            asset_data.clear();
            if let Some((prev, text)) = sources.last_mut()
                && *prev == id
            {
                text.push_str(source);
            } else {
                sources.push((id, source.to_owned()));
            }
            continue;
        }
        if let Message::ReplaceScripts { count } = frame.message {
            asset_data.clear();
            if count == 0 || count != sources.len() {
                sources.clear();
                luau::fail(frame.request, "incomplete script replacement");
                continue;
            }
            let edits = sources
                .drain(..)
                .map(|(id, text)| Edit::Set {
                    id,
                    name: "Source".into(),
                    value: Value::Text(text),
                })
                .collect();
            luau::submit(
                frame.request,
                Job::Transaction {
                    label: "Replace".into(),
                    edits,
                    drag: false,
                    phase: None,
                },
            );
            continue;
        }
        if !sources.is_empty()
            && let Message::WriteScript { id, source }
            | Message::AnalyzeScript { id, source }
            | Message::ReloadScript { id, source, .. } = &mut frame.message
        {
            if sources.len() != 1 || sources[0].0 != *id {
                sources.clear();
                luau::fail(frame.request, "mismatched script chunks");
                continue;
            }
            let prefix = &mut sources[0].1;
            prefix.push_str(source);
            *source = prefix;
        }
        let result = dispatch(&frame, std::mem::take(&mut asset_data));
        sources.clear();
        if let Err(e) = result {
            orphaned(&e);
        }
    }
}

/// Where the frontend's end left the unsaved changes; set, file dialogs answer themselves.
static RECOVERY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn recovery() -> Option<&'static str> {
    RECOVERY.get().map(String::as_str)
}

/// The next recovery file of `place` in Studio's folder for them.
fn recovery_file(place: &str) -> Option<std::path::PathBuf> {
    let dir = crate::fs::autosaves()?;
    let _ = std::fs::create_dir_all(&dir);
    let name = std::path::Path::new(place).file_name();
    let name = name.and_then(|n| n.to_str()?.split('.').next());
    (0..)
        .map(|i| format!("{}_AutoRecovery_{i}.rbxl", name.unwrap_or("Place")))
        .map(|file| dir.join(crate::fs::copy_name(&file)))
        .find(|p| !p.exists())
}

/// Where the recovery copy of `place` goes while Studio's folder has no room, until the place
/// opens again.
fn beside(place: &str) -> std::path::PathBuf {
    std::path::Path::new(place).with_extension("recovered.rbxl")
}

/// Write what the driver would have beside its port (`listen::leave_note` in renium-headless). `aged`: the
/// copy is an earlier one.
fn tell_copy(aged: bool, copy: Option<PathBuf>) -> Option<()> {
    let (copy, logs) = (copy?, std::env::var_os("RENIUM_HEADLESS_LOGS")?);
    let left = std::fs::read(Path::new(&logs).parent()?.join("unsaved.json")).ok()?;
    let mut about: serde_json::Value = serde_json::from_slice(&left).ok()?;
    let file = about.as_object_mut()?.remove("file")?;
    if aged {
        let age = copy.metadata().ok()?.modified().ok()?.elapsed();
        about["age"] = age.unwrap_or_default().as_secs().into();
    }
    about["copy"] = json!(copy);
    let part = format!("{}.part", file.as_str()?);
    std::fs::write(&part, about.to_string()).ok()?;
    std::fs::rename(part, file.as_str()?).ok()
}

/// The frontend is gone without a Shutdown: it crashed or was ended. Unsaved changes go into a
/// recovery file like those of Studio's autosave, which it offers when the place opens again.
fn orphaned(e: &str) -> ! {
    use std::time::Duration;
    leave();
    if crate::headless::no_shell() {
        crate::signin::shutdown();
        crate::plugins::end_waits();
        if crate::launch::test_server() {
            // The editor lost its pipe too. Let its Stop reach this server and
            // give the game time to save before falling back to a forced exit.
            std::thread::sleep(SERVER_END + Duration::from_secs(5));
        } else if !qt::test_process() {
            let (done, wait) = std::sync::mpsc::channel();
            after_test(move || {
                let _ = done.send(());
            });
            let _ = wait.recv();
        }
    }
    let limit = Duration::from_secs(60);
    let mut patience = Patience::new(limit, patience::own());
    let mut wait = |busy: fn() -> bool| {
        while busy() && !patience.over(patience::own) {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    // What a test changed in its own process ends with it.
    let changed = || luau::dirty() && !qt::test_process();
    line(format_args!(
        "frontend gone, unsaved changes: {}",
        changed()
    ));
    // Nobody takes pictures any more, so drawing must not wait for that.
    crate::frame::shutdown();
    crate::plugins::unpark_for(patience::most(limit).as_millis() as u64);
    wait(saving);
    // Whoever opens the place again meanwhile must not get it read-only.
    let _ = qt::release_locks();
    // Without a file, Studio calls it by its number on Roblox and looks for that name (0x7c72840).
    let place = luau::document_path().unwrap_or_else(|| {
        match luau::PLACE_ID.load(std::sync::atomic::Ordering::Relaxed) {
            0 => String::new(),
            id => id.to_string(),
        }
    });
    if changed()
        && let Some(file) = recovery_file(&place)
    {
        let full = obstacle(&file.to_string_lossy()).is_some();
        let file = if full && std::path::Path::new(&place).is_absolute() {
            beside(&place)
        } else {
            file
        };
        let _ = RECOVERY.set(file.to_string_lossy().into_owned());
        follow_save(0, true, false);
        if saving() {
            let _ = qt::on_main(|| {
                let _ = trigger_save(SAVE_AS);
            });
        }
        let unwritten = || {
            luau::document_path().as_deref() != recovery()
                || !recovery().is_some_and(|copy| Path::new(copy).exists())
        };
        wait(saving);
        line(format_args!(
            "recovery file: {:?}, written: {}",
            recovery(),
            !unwritten()
        ));
        if crate::headless::no_shell() {
            let copy = recovery().filter(|_| !unwritten()).map(PathBuf::from);
            tell_copy(copy.is_none(), copy.or_else(crate::fs::last_copy));
        } else if let Some(copy) = recovery().filter(|_| !unwritten()) {
            let last = crate::fs::COPY.lock().unwrap();
            let before = if last.is_empty() { &place } else { &*last };
            crate::fs::note_copy(copy.as_ref(), before);
        }
    }
    // Else the place's `.lock` stays beside it.
    let _ = qt::release_locks();
    trace::fault(code::PIPE, e)
}

fn edit(e: &renium_ipc::Edit<'_>) -> Edit {
    match e {
        renium_ipc::Edit::RigLabel {
            descriptor,
            label,
            value,
        } => Edit::RigLabel {
            descriptor: *descriptor,
            label: label.clone(),
            value: value.clone(),
        },
        renium_ipc::Edit::AnimationGraph { graph, changes } => Edit::AnimationGraph {
            graph: *graph,
            changes: changes.clone(),
        },
        renium_ipc::Edit::Path2D { id, points, closed } => Edit::Path2D {
            id: *id,
            points: points.clone(),
            closed: *closed,
        },
        renium_ipc::Edit::Set(p) => Edit::Set {
            id: p.id,
            name: p.name.into(),
            value: Value::owned(&p.value),
        },
        renium_ipc::Edit::Create {
            parent,
            class,
            name,
        } => Edit::Create {
            parent: *parent,
            class: (*class).into(),
            name: Some((*name).into()),
            select: true,
            insert: false,
        },
        renium_ipc::Edit::CreateIncremented { parent, class } => Edit::Create {
            parent: *parent,
            class: (*class).into(),
            name: None,
            select: true,
            insert: false,
        },
        renium_ipc::Edit::InsertObject {
            parent,
            class,
            increment,
            select,
        } => Edit::Create {
            parent: *parent,
            class: (*class).into(),
            name: (!*increment).then(|| (*class).into()),
            select: *select,
            insert: true,
        },
        renium_ipc::Edit::Move { id, parent, .. } => Edit::Move {
            id: *id,
            parent: *parent,
        },
        renium_ipc::Edit::Delete(id) => Edit::Delete(*id),
        renium_ipc::Edit::Attribute(p) => Edit::Attribute {
            id: p.id,
            name: p.name.into(),
            value: Value::owned(&p.value),
        },
        renium_ipc::Edit::Tag { id, name, present } => Edit::Tag {
            id: *id,
            name: (*name).into(),
            present: *present,
        },
        renium_ipc::Edit::ClearModelPivot(id) => Edit::ClearModelPivot(*id),
        renium_ipc::Edit::NamedValue(p) => {
            Edit::NamedValue(p.id, p.name.into(), Value::owned(&p.value))
        }
        renium_ipc::Edit::PivotTo { id, cframe, scale } => Edit::PivotTo {
            id: *id,
            cframe: *cframe,
            scale: *scale,
        },
        renium_ipc::Edit::Reset { id, name } => Edit::Reset {
            id: *id,
            name: (*name).into(),
        },
    }
}

fn dispatch(frame: &Frame<'_>, asset_data: Vec<u8>) -> Result<(), String> {
    let request = frame.request;
    match frame.message {
        Message::PublishWithNotes { .. } => {
            line(format_args!("command {request} PublishWithNotes"))
        }
        Message::SaveAssistant(_) => line(format_args!("command {request} SaveAssistant")),
        Message::Mcp(_) => line(format_args!("command {request} Mcp")),
        Message::CloudRequest { .. } => line(format_args!("command {request} CloudRequest")),
        _ => line(format_args!("command {request} {:?}", frame.message)),
    }
    if let Some(r) = crate::plugins::dispatch(frame) {
        return r;
    }
    if let Message::OpenDocument { .. }
    | Message::OpenTemplate { .. }
    | Message::OpenCloudPlace { .. } = frame.message
    {
        luau::bytecode::opening();
    }
    let job = match &frame.message {
        Message::OpenDocument { path } => return open(frame.request, path),
        Message::FileDialogResult(paths) => return crate::file_dialog::answer(request, paths),
        Message::MessageBoxResult(button) => {
            return headless_result(request, crate::message_box::answer(request, *button));
        }
        Message::QueryStartPage => Job::StartPage,
        Message::StartPageFind { term, names } => Job::StartPageFind((*term).into(), names.clone()),
        Message::CloseDocument { exit } => return luau::close(frame.request, *exit),
        Message::DialogResponse(body) => {
            luau::dialog_answered(body);
            Job::Lua {
                name: "dialog",
                args: (*body).into(),
                raw: Raw(Vec::new()),
            }
        }
        Message::CancellableDialog(body) => {
            luau::cancel_opening();
            Job::Lua {
                name: "cancellableDialog",
                args: (*body).into(),
                raw: Raw(Vec::new()),
            }
        }
        Message::SelectChatVersion => lua("selectChatVersion", json!({})),
        Message::Color3Args(args) => lua("color3", json!({ "args": args })),
        Message::TutorialTile { start } => Job::Tutorial(match start {
            true => c"startTutorial",
            false => c"setTutorialBannerClosed",
        }),
        Message::TutorialPopupClosed => Job::Tutorial(c"setTutorialPopupClosed"),
        Message::OpenTemplate {
            universe_id,
            place_id,
        }
        | Message::OpenCloudPlace {
            universe_id,
            place_id,
        } => Job::Template(*universe_id, *place_id),
        Message::SaveAssistant(data) | Message::Mcp(data) => Job::Lua {
            name: if matches!(frame.message, Message::Mcp(_)) {
                "mcp"
            } else {
                "saveAssistant"
            },
            args: if asset_data.is_empty() {
                (*data).to_owned()
            } else {
                let Ok(json) = String::from_utf8(asset_data) else {
                    return refuse(request, "invalid message encoding");
                };
                json
            },
            raw: Raw(Vec::new()),
        },
        Message::SaveDocument { save_as } => {
            let (request, save_as) = (frame.request, *save_as);
            return luau::after_edits(move || save(request, save_as)).or_else(|e| {
                reply(
                    request,
                    Message::BackendFault {
                        code: code::QT,
                        detail: &e,
                    },
                )
            });
        }
        Message::KeepStepping(ms) => {
            crate::frame::hold(u64::from(*ms));
            return Ok(());
        }
        Message::DrawOn(luid) => {
            crate::d3d::draw_on(*luid);
            return Ok(());
        }
        Message::FinishCapture(id) => {
            if !crate::headless::finish(*id) && crate::headless::no_shell() {
                return refuse(request, "the capture has ended");
            }
            return headless_result(request, Ok(()));
        }
        Message::Capture(capture) => {
            return crate::headless::capture(frame.request, capture)
                .or_else(|e| refuse(frame.request, &e));
        }
        Message::RequestFrame {
            width,
            height,
            scale,
        } => {
            if crate::headless::on() {
                // A viewer opened, or closed with a size of zero.
                if *width == 0 {
                    crate::headless::release_after(std::time::Duration::from_secs(5));
                } else {
                    qt::on_main(crate::frame::show)?;
                }
            }
            crate::frame::request(
                crate::frame::Target::Viewport,
                frame.request,
                *width,
                *height,
                *scale,
            );
            return Ok(());
        }
        Message::ViewBehind {
            width,
            height,
            scale,
        } => {
            crate::frame::view_behind((*width, *height, *scale));
            return Ok(());
        }
        Message::QueryCreatableClasses => lua(
            "creatableClasses",
            json!({
                "recommended": studio_setting(renium_ipc::RECOMMENDED_ONLY) == "true",
                "expanded_view": studio_setting(renium_ipc::INSERT_WINDOW_EXPANDED) == "true",
            }),
        ),
        Message::Material(renium_ipc::materials::MaterialRequest::Import { target, path }) => {
            let file = match std::fs::read(path) {
                Ok(file) => file,
                Err(e) => return refuse(frame.request, &format!("{path}: {e}")),
            };
            let name = std::path::Path::new(path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            Job::Lua {
                name: "material",
                args: json!({"Texture":{"target":target,"name":name}}).to_string(),
                raw: Raw(file),
            }
        }
        Message::BetaFeatures(body) => {
            return crate::beta_features::request(frame.request, body);
        }
        Message::StudioSettings(body) => {
            return crate::studio_settings::request(frame.request, body);
        }
        Message::InputConfig(body) => return crate::input_config::request(frame.request, body),
        Message::MergeDrafts(body) => return crate::merge::request(body),
        Message::PlaceAvatarPreviews(spacing) => Job::PlaceAvatarPreviews(*spacing),
        Message::PlaceSecurity(place, op) => Job::PlaceSecurity(*place, op.clone()),
        Message::AutoSetup(input) => Job::AutoSetup(input.clone()),
        Message::AvatarViewport(view) => Job::AvatarViewport(view.clone()),
        Message::AvatarSave(items, batch) => Job::AvatarSave(items.clone(), *batch),
        Message::AvatarValidation(id, force) => Job::AvatarValidation(*id, *force),
        Message::ExportAccessories(action) => Job::ExportAccessories(*action),
        Message::DynamicHead(action) => Job::DynamicHead(action.clone()),
        Message::CageMesh(action) => Job::CageMesh(*action),
        Message::FitAccessory(action) => Job::FitAccessory(action.clone()),
        Message::TestAvatarSetup(avatar) => Job::TestAvatarSetup(*avatar),
        Message::ImportAvatar(action) => Job::ImportAvatar(action.clone()),
        Message::AvatarSettings(args) => Job::Lua {
            name: "avatarSettings",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::TourPlay => Job::TourPlay,
        Message::Tour(args) => Job::Lua {
            name: "tour",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::Material(renium_ipc::materials::MaterialRequest::Pick(material)) => {
            Job::PickMaterial(material.clone())
        }
        Message::Material(renium_ipc::materials::MaterialRequest::Viewer(action)) => {
            Job::TextureViewer(action.clone())
        }
        Message::Material(renium_ipc::materials::MaterialRequest::Texturing(
            renium_ipc::materials::TextureRequest::Focus { meshes, uri },
        )) => Job::FocusTexture(meshes.clone(), uri.clone()),
        Message::Material(action) => lua("material", json!(action)),
        Message::InFront(on) => return crate::front::set(*on),
        Message::QueryRibbon { actions, .. } if qt::test_process() => {
            let switches: Vec<_> = actions.iter().filter_map(|a| qt::native(a)).collect();
            return qt::on_main(move || crate::plugins::watch_switches(&switches));
        }
        Message::QueryRibbon { settings, actions } => lua(
            "ribbon",
            json!({"settings": &**settings, "actions": &**actions}),
        ),
        Message::Modeling(args) => Job::Lua {
            name: "modeling",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::ModerationAction { token, action } => lua(
            "moderationDialog",
            json!({ "token": token, "action": action }),
        ),
        Message::DiscoverAudio => lua("discoverAudio", json!({})),
        Message::UpdateStatus(..) => lua("updateStatus", json!({})),
        Message::OpenPlayer(ids) => lua("openPlayer", json!({"ids":ids.to_vec()})),
        Message::EditPlayer { id, action } => lua("editPlayer", json!({"id":id,"action":action})),
        Message::OpenDynamics(ids) => lua("openDynamics", json!({"ids":ids.to_vec()})),
        Message::OpenEqualizer(ids) => lua("openEqualizer", json!({"ids":ids.to_vec()})),
        Message::EditEqualizer { id, action } => {
            use renium_ipc::EqualizerAction::*;
            lua(
                "equalizer",
                match action {
                    Set {
                        dragging,
                        values,
                        filter,
                        bypass,
                    } => {
                        json!({"id":id,"values":values,"filter":filter,"bypass":bypass,"dragging":dragging})
                    }
                    Response { values, filter, hz } => {
                        json!({"id":id,"values":values,"filter":filter,"hz":hz})
                    }
                    Analyze(on) => json!({"id":id,"analyze":on}),
                    Close => json!({"id":id}),
                },
            )
        }
        Message::EditDynamics {
            dragging,
            id,
            bypass,
            values,
            analyze,
        } => lua(
            "editDynamics",
            json!({"id":id,"bypass":bypass,"values":values,"analyze":analyze,"dragging":dragging}),
        ),
        Message::OpenAudioCurve { directional, ids } => lua(
            "openAudioCurve",
            json!({"directional": directional, "ids":ids.to_vec()}),
        ),
        Message::EditAudioCurve {
            dragging,
            directional,
            id,
            points,
        } => lua(
            "editAudioCurve",
            json!({"directional": directional, "id":id,"points":points,"dragging":dragging}),
        ),
        Message::SetAudioMonitor { enabled, metering } => lua(
            "audioMonitor",
            json!({ "enabled": enabled, "metering": metering }),
        ),
        Message::QueryPropertyChoices { source, id, name } => lua(
            "propertyChoices",
            json!({"source":source,"id":id,"name":name}),
        ),
        Message::PropertyPlayback(id, action) => {
            lua("propertyPlayback", json!({"id":id,"action":action}))
        }
        Message::QueryGuiLayout => lua("guiLayout", json!({})),
        Message::QueryGuiRects(ids) => lua("guiLayout", json!({ "ids": ids })),
        Message::QuerySliceSource(id) => lua("sliceSource", json!(id)),
        Message::ReadTags { world } => lua("readTags", json!(world)),
        Message::ReadStyles { id, probes } => lua("styles", json!({"id": id, "probes": &**probes})),
        Message::UnwatchEditor(source) => lua("unwatchEditor", json!(source)),
        Message::QueryGuiOcclusion(ids) => lua("guiOcclusion", json!(ids)),
        Message::EditGuiText(id) => lua("editGuiText", json!(id)),
        Message::EditStyles(args) => Job::Lua {
            name: "editStyles",
            args: (*args).to_owned(),
            raw: Raw(Vec::new()),
        },
        Message::EditTags(args) => Job::Lua {
            name: "editTags",
            args: (*args).to_owned(),
            raw: Raw(Vec::new()),
        },
        Message::SetSliceCenter(id, rect) => lua("setSliceCenter", json!({"id":id,"rect":rect})),
        Message::QueryGuiHits(point) => lua("guiHits", json!(point)),
        Message::Footer(args) => Job::Lua {
            name: "footer",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::Gen3d(args) => Job::Lua {
            name: "gen3d",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::LogSuperTemplateEvent => lua("superTemplateEvent", json!({})),
        Message::AssetConfig(args) => Job::Lua {
            name: "assetConfig",
            args: (*args).into(),
            raw: Raw(Vec::new()),
        },
        Message::Localization(args) => Job::Lua {
            name: "localization",
            args: (*args).into(),
            raw: Raw(asset_data),
        },
        Message::AssetImport(args) | Message::AssetExport(args) => Job::Lua {
            name: if matches!(frame.message, Message::AssetImport(_)) {
                "assetImport"
            } else {
                "assetExport"
            },
            args: (*args).into(),
            raw: Raw(asset_data),
        },
        Message::SetRibbonSetting { key, option } => {
            lua("ribbonSet", json!({"key": key, "option": option}))
        }
        Message::QueryActionIcon { uri, icon } => {
            if let Some(token) = icon
                .strip_prefix("moderation-evidence:")
                .and_then(|s| s.parse::<u64>().ok())
            {
                lua("moderationEvidence", json!({"uri":uri,"token":token}))
            } else if let Some(key) = icon.strip_prefix("config-icon:") {
                lua("creatorConfig", json!({"uri":uri,"icon":key}))
            } else {
                lua("actionIcon", json!({"uri": uri, "icon": icon}))
            }
        }
        Message::QueryHierarchy(roots) => Job::Hierarchy(roots.to_vec()),
        Message::QueryExplorerPath(id) => Job::ExplorerPath(*id),
        Message::QueryInsertRecommendations(parent, classes) => Job::InsertRecommendations(
            *parent,
            classes.iter().map(|&name| name.to_owned()).collect(),
        ),
        Message::WatchExplorerRows(ids) => lua("watchExplorerRows", json!(&**ids)),
        Message::StreamExplorerInstance(id) => lua("streamExplorer", json!(id)),
        Message::DropExplorerSelection(parent) => Job::DropExplorerSelection(*parent),
        Message::RenameExplorerInstance(id, name) => {
            Job::RenameExplorerInstance(*id, (*name).into())
        }
        Message::QueryExplorerMenu {
            actions,
            flags,
            watch,
        } => {
            let mut args = json!({"actions": &**actions, "flags": &**flags, "watch": watch});
            if qt::test_process() {
                let request = frame.request;
                let actions: Vec<String> = actions.iter().map(|a| a.to_string()).collect();
                return qt::on_main(move || {
                    args["items"] = json!(qt::native_menu(&actions));
                    luau::submit(request, lua("explorerMenu", args));
                });
            }
            lua("explorerMenu", args)
        }
        // Keep ApplyColor behind the pick on the Qt queue even for two rapid clicks.
        Message::InvokeExplorerAction(action @ "BuilderTools/ApplyColor") => {
            let request = frame.request;
            let job = lua("explorerActions", json!({"invoke": action}));
            return qt::on_main(move || luau::submit(request, job));
        }
        Message::InvokeExplorerAction(action)
            if matches!(
                *action,
                "Audio/Find Playing"
                    | "Audio/Stop Playing"
                    | "Audio/Select Inputs"
                    | "Audio/Select Outputs"
                    | "Audio/Migrate"
                    | "Audio/Wire Up"
            ) || action.starts_with("Audio/Insert/") =>
        {
            lua("audioAction", json!({"item": &action[6..]}))
        }
        // Asked of a test's server, whose process has no plugin.
        Message::InvokeExplorerAction(action) if action.starts_with("RunTools/AddClients/") => lua(
            "addPlayers",
            json!(action["RunTools/AddClients/".len()..].parse::<u8>().ok()),
        ),
        // Asked of a test client, whose process has Studio's action but no plugin.
        Message::InvokeExplorerAction("RunTools/ExitClient") => {
            let request = frame.request;
            return qt::on_main(move || {
                if let Err(e) = qt::trigger("exitClientAction") {
                    luau::fail(request, &e);
                }
            });
        }
        Message::InvokeExplorerAction(action) if qt::native(action).is_some() => {
            let request = frame.request;
            let name = qt::native(action).unwrap_or_default();
            return qt::on_main(move || {
                if let Err(e) = qt::trigger(name) {
                    luau::fail(request, &e);
                }
            });
        }
        Message::InvokeExplorerAction(action) => match luau::simulation_action(action) {
            Some((sim, all)) => {
                luau::simulate(sim, all);
                return Ok(());
            }
            None => luau::constraint_action(action)
                .unwrap_or_else(|| lua("explorerActions", json!({"invoke": action}))),
        },
        Message::ExplorerSetting {
            key: key @ (renium_ipc::RECOMMENDED_ONLY | renium_ipc::INSERT_WINDOW_EXPANDED),
            value,
        } => {
            set_studio_setting(key, value);
            return Ok(());
        }
        Message::ExplorerSetting { key, value } => Job::Lua {
            name: "explorerActions",
            args: format!(r#"{{"setting":{},"value":{value}}}"#, json!(key)),
            raw: Raw(Vec::new()),
        },
        Message::QueryExplorerFilter {
            query,
            roots,
            search,
        } => Job::ExplorerFilter((*query).into(), roots.to_vec(), *search),
        Message::StopExplorerFilter => Job::StopExplorerFilter,
        Message::QueryChildren { parent, cursor } => Job::Children {
            parent: *parent,
            cursor: *cursor,
        },
        Message::QueryProperties { id, cursor } | Message::InspectProperties { id, cursor } => {
            Job::Properties {
                id: *id,
                cursor: *cursor,
                inspect: matches!(frame.message, Message::InspectProperties { .. }),
            }
        }
        Message::InspectSelection(ids) | Message::InspectGroup(ids) => Job::InspectSelection(
            ids.to_vec(),
            matches!(frame.message, Message::InspectSelection(_)),
        ),
        Message::ApplyTransaction { label, edits } | Message::UpdateDrag { label, edits } => {
            Job::Transaction {
                label: (*label).into(),
                edits: edits.iter().map(edit).collect(),
                drag: matches!(frame.message, Message::UpdateDrag { .. }),
                phase: None,
            }
        }
        Message::EditProperties { name, edits, phase } => Job::Transaction {
            label: (*name).into(),
            edits: edits.iter().map(edit).collect(),
            drag: false,
            phase: Some(*phase),
        },
        Message::TutorialClick { point, size, phase } => Job::Pick {
            x: point[0],
            y: point[1],
            width: size[0],
            height: size[1],
            mode: match *phase {
                renium_ipc::TutorialPick::Press(mode)
                | renium_ipc::TutorialPick::Click { mode, .. } => mode,
                renium_ipc::TutorialPick::Release => renium_ipc::PickMode::Select,
            },
            tutorial: Some(*phase),
        },
        Message::Pick {
            x,
            y,
            width,
            height,
            mode,
        } => Job::Pick {
            x: *x,
            y: *y,
            width: *width,
            height: *height,
            mode: *mode,
            tutorial: None,
        },
        Message::SelectAssistantImage => lua("selectAssistantImage", json!({})),
        Message::SetSelection(ids) => Job::Select(ids.to_vec()),
        Message::SelectPrinted(number) => Job::SelectPrinted(*number),
        Message::QueryCamera => Job::QueryCamera,
        Message::ToggleProjection => Job::ToggleProjection,
        Message::DeselectAudio(ids) => Job::DeselectAudio(ids.to_vec()),
        Message::DragSelect(step) => Job::DragSelect(*step),
        Message::FrameAudioSources => Job::FrameAudioSources,
        Message::QueryAudioWheel(wheel) => Job::QueryAudioWheel(*wheel),
        Message::QueryViewport { audio, inactive } => Job::QueryViewport {
            audio: *audio,
            inactive: *inactive,
        },
        Message::BoxSelect {
            origin,
            planes,
            extend,
            alt,
        } => Job::BoxSelect {
            origin: *origin,
            planes: *planes,
            extend: extend.to_vec(),
            alt: *alt,
        },
        Message::DeviceSimulator { operation, value } => {
            lua("device", json!({ "op": operation, "value": value }))
        }
        Message::PlayerEmulator(profile) => lua("player", json!({ "profile": profile })),
        Message::Emulate(op) => Job::Emulate(op.clone()),
        Message::Controller(args) => Job::Lua {
            name: "controller",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::CollaborationJoin(args) => Job::Lua {
            name: "collaborationJoin",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::CreatorConfig(args) => Job::Lua {
            name: "creatorConfig",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::InputActions(args) => Job::Lua {
            name: "inputs",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::QueryBounds(ids) => Job::Bounds(ids.to_vec()),
        Message::SearchInstances { query, limit } => Job::Search {
            query: (*query).into(),
            limit: *limit,
        },
        Message::Undo => Job::Undo,
        Message::Redo => Job::Redo,
        Message::SetCamera {
            transform,
            vertical_fov,
            focus_position,
            ..
        } => Job::Camera {
            transform: *transform,
            fov: *vertical_fov,
            focus: *focus_position,
        },
        Message::Drag { label, op } => Job::Drag {
            label: (*label).into(),
            op: *op,
        },
        Message::Handles(list) => Job::Handles(list.to_vec()),
        Message::Stacks(file) => {
            crate::stacks::write(file.to_string());
            return Ok(());
        }
        Message::Shutdown => {
            line(format_args!("shutdown requested"));
            if crate::headless::no_shell() {
                crate::signin::shutdown();
            }
            crate::signin::cancel_retry("shutdown");
            crate::plugins::end_waits();
            let request = frame.request;
            after_test(move || {
                crate::patch::finish();
                // The engine steps through its own close path; it never parks again.
                crate::frame::shutdown();
                crate::frame::begin();
                // The engine's own exit closes the place session, which releases its lock file.
                if let Err(e) = qt::on_main(exit_engine) {
                    luau::fail(request, &e);
                }
                // A document with unsaved changes stays open behind the engine's save prompt,
                // which waits on the stripped dialog plugin: discard it, see `abandon`. So is one
                // that still steps some time after the close.
                if luau::asks_to_save() {
                    let (wait, steps) = if luau::dirty() { (0, 0) } else { (1500, 45) };
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(wait));
                        luau::submit(0, Job::Abandon(steps));
                    });
                }
            });
            return Ok(());
        }
        Message::LoginPage(action) => {
            crate::signin::open(frame.request, *action);
            return Ok(());
        }
        Message::LoginAnswer(url) => {
            crate::signin::answer(frame.request, url.0.into());
            return Ok(());
        }
        Message::VersionSummary { token, place, date } => lua(
            "versionSummary",
            json!({"token":token, "place":place, "date":date, "blocked":crate::fs::isolate_dir().is_some()}),
        ),
        Message::QuickSignIn(open) => lua(
            "quickSignIn",
            json!(*open && crate::fs::isolate_dir().is_none()),
        ),
        Message::QueryAccounts => match saved_accounts() {
            Ok(saved) => lua("accounts", json!({ "saved": saved })),
            Err(e) => return refuse(frame.request, &e),
        },
        // The sign-in of this machine is shared by every run, so a test cannot change it.
        Message::SwitchAccount { .. } | Message::AddAccount | Message::SignOut
            if crate::fs::isolate_dir().is_some() =>
        {
            return refuse(frame.request, "a test run cannot change the account");
        }
        Message::SwitchAccount { user_id } => {
            let saved = match saved_accounts() {
                Ok(saved) => saved,
                Err(e) => return refuse(frame.request, &e),
            };
            if !saved.iter().any(|a| a["user_id"] == *user_id) {
                return refuse(
                    frame.request,
                    "that account is not signed in to Studio on this machine",
                );
            }
            lua("switch", json!({ "user_id": user_id, "saved": saved }))
        }
        Message::AddAccount => {
            crate::launch::account(frame.request, "addAccountAction".into(), None);
            return Ok(());
        }
        Message::WatchAssistant(open) => lua("watchAssistant", json!(open)),
        Message::WatchToolbox {
            open,
            action,
            all_users,
        } => lua(
            "watchToolbox",
            json!({"open":open, "action":action, "allUsers":all_users}),
        ),
        Message::CloudRequest {
            method,
            url,
            content_type,
            body,
        } => {
            if !roblox_url(url) {
                return refuse(
                    frame.request,
                    "CloudRequest only reaches https://*.roblox.com and *.rbxcdn.com",
                );
            }
            Job::Lua {
                name: "cloud",
                args: json!({ "method": method, "url": url, "content_type": content_type })
                    .to_string(),
                raw: Raw(if asset_data.is_empty() {
                    body.to_vec()
                } else {
                    asset_data
                }),
            }
        }
        // The backend reads the file, so an upload is not bound by MAX_PAYLOAD.
        Message::UploadAsset {
            kind,
            name,
            path,
            group_id,
        } => {
            let file = match std::fs::read(path) {
                Ok(file) => file,
                Err(e) => return refuse(frame.request, &format!("{path}: {e}")),
            };
            let path = std::path::Path::new(path);
            let extension = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase());
            Job::Lua {
                name: "upload",
                args: json!({
                    "kind": kind,
                    "name": name,
                    "group_id": group_id,
                    "file": path.file_name().map(|n| n.to_string_lossy().replace('"', "")),
                    "mime": mime(extension.as_deref().unwrap_or_default()),
                })
                .to_string(),
                raw: Raw(file),
            }
        }
        Message::ActivityLink(event, key) => Job::ActivityLink(*event, (*key).into()),
        Message::ActivityWatch(id, open) => Job::ActivityWatch(*id, *open),
        Message::PublishAs(target) => Job::PublishAs(target.clone()),
        Message::PublishPlace {
            universe_id,
            place_id,
            publish,
        } => lua(
            "publish",
            json!({ "universe_id": universe_id, "place_id": place_id, "publish": publish }),
        ),
        Message::PublishWithNotes {
            universe_id,
            place_id,
            publish,
            title,
            description,
        } => Job::Lua {
            name: "publish",
            args: json!({"universe_id":universe_id, "place_id":place_id,"publish":publish})
                .to_string(),
            raw: Raw(json!({"Title":title,"Description":description})
                .to_string()
                .into_bytes()),
        },
        Message::InsertCloudAsset { kind, asset_id } => {
            lua("insertCloud", json!({ "kind": kind, "asset_id": asset_id }))
        }
        Message::InsertCloudAssetAs {
            kind,
            asset_id,
            mode,
        } => lua(
            "insertCloud",
            json!({ "kind": kind, "asset_id": asset_id, "mode": mode }),
        ),
        Message::InsertMedia {
            kind,
            asset_id,
            name,
        } => lua(
            "insertMedia",
            json!({ "kind": kind, "asset_id": asset_id, "name": name }),
        ),
        Message::SetTeamCreate { enabled } => lua("teamCreate", json!({ "enabled": enabled })),
        Message::PutBack { path } => match std::fs::read(path) {
            Ok(file) => Job::Lua {
                name: "putBack",
                args: "null".into(),
                raw: Raw(file),
            },
            Err(e) => return refuse(frame.request, &format!("{path}: {e}")),
        },
        Message::ConnectionIndicator(None) => return crate::message_box::dismiss_connection(),
        Message::QueryCollaborators => lua("collaborators", json!({})),
        Message::TeamCreate(action) => Job::TeamCreate(*action),
        Message::QueryDrafts => lua("drafts", json!({})),
        Message::AnnotationNotes { play, args } => Job::Lua {
            name: if *play {
                "annotationPlayNotes"
            } else {
                "annotationNotes"
            },
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::AnnotationRequest(args) => Job::Lua {
            name: "annotations",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::PreviewToolboxAudio(id) => lua("previewAudio", json!({"id":id})),
        // Base64 would overflow one IPC frame for a full-size search image.
        Message::SearchStoreImage { path, parameters } => {
            use base64::prelude::*;
            use std::io::Read;
            let mut image = Vec::new();
            if let Err(e) =
                std::fs::File::open(path).and_then(|f| f.take(1_048_577).read_to_end(&mut image))
            {
                return refuse(frame.request, &e.to_string());
            }
            if image.len() > 1_048_576
                || !(image.starts_with(b"\x89PNG\r\n\x1a\n") || image.starts_with(&[255, 216, 255]))
            {
                return refuse(frame.request, "Select a PNG or JPEG no larger than 1 MB.");
            }
            let Ok(serde_json::Value::Object(mut params)) = serde_json::from_str(parameters) else {
                return refuse(frame.request, "Invalid image search");
            };
            params.insert("image".into(), BASE64_STANDARD.encode(image).into());
            Job::Lua{
                name:"cloud",
                args:json!({"method":"POST","url":"https://apis.roblox.com/toolbox-service/v2/assets:search","content_type":"application/json-patch+json"}).to_string(),
                raw:Raw(serde_json::to_vec(&params).unwrap()),
            }
        }
        Message::ShareAssetAccess(ids) => lua("shareAccess", json!(ids.to_vec())),
        Message::PublishAssetVersion { asset_id, version } => lua(
            "publishAsset",
            json!({"AssetId": asset_id, "VersionNumber": version}),
        ),

        Message::DraftCommand {
            action: renium_ipc::DraftAction::ShowDiff,
            ids,
        } => lua("draftDiff", json!(ids.to_vec())),
        Message::DraftCommand { action, ids } => {
            lua("draft", json!({ "action": action, "ids": ids.to_vec() }))
        }
        Message::WatchAssetSearch(token) => lua("watchAssetSearch", json!(token)),
        Message::ManageCollaborators(action) => lua(
            "manageCollaborators",
            json!({"action":action,"isolated":crate::fs::isolate_dir().is_some()}),
        ),
        Message::DraftWatch(token) => lua("draftWatch", json!(token)),
        Message::SignOut => {
            crate::signin::leaving();
            lua("signOut", json!({}))
        }
        Message::InboxCommand(command) => Job::Inbox(command.clone()),
        Message::QueryNotifications => lua("notifications", json!({})),
        Message::MarkNotificationRead { id } => lua("markRead", json!({ "id": id })),
        Message::SearchToolbox {
            tab,
            kind,
            sort,
            query,
            inventory,
            cursor,
            limit,
        } => lua(
            "toolbox",
            json!({ "tab": tab, "kind": kind, "sort": sort, "query": query, "inventory": inventory, "cursor": cursor, "limit": limit }),
        ),
        Message::QueryRigMappings(query) => Job::RigMappings(query.clone()),
        Message::ReadAnimationClip(id, error) => Job::ReadAnimationClip(*id, (*error).into()),
        Message::Animation { json } => Job::Lua {
            name: "animation",
            args: (*json).to_owned(),
            raw: Raw(Vec::new()),
        },
        Message::PluginManagement { json } => Job::Lua {
            name: "pluginManagement",
            args: (*json).to_owned(),
            raw: Raw(Vec::new()),
        },
        Message::RibbonLayout { json } => Job::Lua {
            name: "ribbonLayout",
            args: (*json).to_owned(),
            raw: Raw(Vec::new()),
        },
        Message::InsertRig { outfit, r6 } => {
            lua("insertRig", json!({ "outfit": outfit, "r6": r6 }))
        }
        Message::InsertAsset { asset_id, parent } => {
            lua("insert", json!({ "asset_id": asset_id, "parent": parent }))
        }
        Message::QueryScriptIndex => lua("scripts", json!({})),
        Message::FindScript(guid) => lua("findScript", json!({ "guid": guid })),
        Message::QueryScriptWindow {
            kind: ScriptWindow::ObjectBrowser,
            query,
            ..
        } if !query.is_empty() => Job::ObjectMembers(query.to_string()),
        Message::QueryScriptWindow { kind, query, .. } if kind.performance_table() => {
            let (request, kind, query) = (frame.request, *kind, query.to_string());
            return qt::on_main(move || match qt::performance::rows(kind, &query) {
                Ok(rows) => service::send(request, &service::Out::ScriptRows(rows)),
                // Hosts without the native scheduler view still expose GetJobsInfo.
                Err(_) if kind == ScriptWindow::TaskScheduler => {
                    luau::submit(request, lua("scriptWindow", json!({"kind":kind})));
                }
                Err(reason) => luau::fail(request, &reason),
            });
        }
        // Watch values and evaluations come from the stopped session (debugger.luau).
        Message::QueryScriptWindow { kind, id, query } => lua(
            match kind {
                ScriptWindow::Watch | ScriptWindow::Evaluate => "inspect",
                ScriptWindow::SceneMonitor => "sceneMonitor",
                _ => "scriptWindow",
            },
            json!({"kind":kind,"id":id,"query":query}),
        ),
        Message::ReadScript { id } => Job::Lua {
            name: "read",
            args: id.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::ReadScripts(ids) => {
            use std::fmt::Write as _;
            let mut args = String::with_capacity(ids.len() * 6);
            for (i, id) in ids.iter().enumerate() {
                if i > 0 {
                    args.push(',');
                }
                let _ = write!(args, "{id}");
            }
            Job::Lua {
                name: "readScripts",
                args,
                raw: Raw(Vec::new()),
            }
        }
        Message::WriteScript { id, source } => lua("write", json!({ "id": id, "source": source })),
        Message::ReloadScript { id, path, source } => lua(
            "reload",
            json!({ "id": id, "path": path, "source": source }),
        ),
        Message::AskScript {
            ask,
            id,
            line,
            col,
            before,
        } => lua(
            "ask",
            json!({ "ask": ask, "id": id, "line": line, "col": col, "before": before }),
        ),
        Message::AnalyzeScript { id, source } => Job::Lua {
            name: "analyze",
            args: id.to_string(),
            raw: Raw(source.as_bytes().to_vec()),
        },
        Message::CloseScript(id) => lua("closeScript", json!(id)),
        Message::ScriptSelection(id, span, view) => lua(
            "scriptSelection",
            json!({ "id": id, "span": span, "view": view }),
        ),
        Message::TerrainRequest(args) => Job::Lua {
            name: "terrain",
            args: args.to_string(),
            raw: Raw(Vec::new()),
        },
        Message::PlayInput { events, panel } => {
            // In JSON only a key or a whole value stands like this: the quotes in a text are escaped.
            let mouse = |event: &str| {
                let has = |part: &&str| event.contains(*part);
                !has(&"\"touch\":") && ["\"mouse\":", "\"wheel\":", "\"move\""].iter().any(has)
            };
            if panel.is_empty() && crate::headless::on() && events.split('}').any(mouse) {
                crate::headless::pointer(true);
            }
            Job::PlayInput {
                events: (*events).into(),
                panel: (*panel).into(),
            }
        }
        Message::QueryInstanceCount => {
            luau::submit_command(frame.request, Job::InstanceCount);
            return Ok(());
        }
        Message::RunCommand { code } => {
            // Studio can stop stepping Edit as soon as a plugin asks for a test.
            // Until the first test step, the driver still sees Edit. Stop refusing
            // commands if we give up on the start.
            if crate::headless::no_shell()
                && luau::play_state() == PlayState::Stopped
                && crate::closing::waits()
                && starts()
            {
                return refuse(request, "a plugin requested a test before the code ran");
            }
            // Pass the source directly, as for script analysis. Only the shell echoes it.
            let job = Job::Lua {
                name: "run",
                args: (!crate::headless::no_shell()).to_string(),
                raw: Raw(code.as_bytes().to_vec()),
            };
            luau::submit_command(frame.request, job);
            return Ok(());
        }
        Message::RunBeside { side, code } => {
            let job = Job::Lua {
                name: "run",
                args: "false".into(),
                raw: Raw(code.as_bytes().to_vec()),
            };
            luau::submit_beside(*side, frame.request, job);
            return Ok(());
        }
        Message::CheckFlagEditor => lua("flags", json!({"check":true})),
        Message::ReadFlags => lua("flags", json!({})),
        Message::RevealFlagOverrides => lua("flags", json!({"reveal":true})),
        Message::WriteFlagOverrides { json, apply } => Job::Lua {
            name: "flags",
            args: json!({"apply":apply}).to_string(),
            raw: Raw(json.as_bytes().to_vec()),
        },
        Message::QueryScene(query) => lua("scene", json!({ "query": query })),
        Message::DebugCollections { contains, action } => match action {
            renium_ipc::CollectionAction::OpenScript { path, line } => {
                lua("collectionScript", json!({"path":path,"line":line}))
            }
            _ => Job::Collections((*contains).to_owned(), action.clone()),
        },
        Message::SelectScene { query, keys } => lua(
            "selectScene",
            json!({ "query": query, "keys": keys.to_vec() }),
        ),
        Message::SetBreakpoint { id, line, enabled } => lua(
            "breakpoint",
            json!({ "id": id, "line": line, "enabled": enabled }),
        ),
        Message::MoveBreakpoints { id, moves } => lua(
            "moveBreakpoints",
            json!({ "id": id, "moves": moves.to_vec() }),
        ),
        Message::EditBreakpoint {
            id,
            line,
            edit: renium_ipc::BreakpointEdit::Insert(settings),
        } => lua(
            "breakpoint",
            json!({ "id": id, "line": line, "enabled": true, "insert": settings }),
        ),
        Message::EditBreakpoint { id, line, edit } => lua(
            "debug",
            json!({ "action": { "EditBreakpoint": { "id": id, "line": line, "edit": edit } } }),
        ),
        // Studio's ribbon has two resumes: ResumeScripts for scripts stopped in a frame,
        // which the debugger session serves, and ResumeMode for a paused simulation. Pause
        // is the simulation's, in every test DataModel. Steps act on the stopped session
        // (debugger.luau); modes and Run to Cursor on the document's breakpoints
        // (backend.luau). Debugger commands expect no reply: stops, resumes and pauses
        // arrive as Debug events.
        Message::DebugCommand(action) => {
            use renium_ipc::DebugAction::*;
            let sim = match action {
                Pause => Some(luau::Sim::Pause),
                Resume if !luau::debug_stopped() => Some(luau::Sim::Resume),
                _ => None,
            };
            if let Some(sim) = sim {
                luau::simulate(sim, true);
                return Ok(());
            }
            let name = match action {
                Never
                | Always
                | Unhandled
                | RunToCursor { .. }
                | SetBreakpointFlag { .. }
                | SetAllBreakpoints(_)
                | DeleteAllBreakpoints => "debug",
                _ => "step",
            };
            luau::submit(0, lua(name, json!({ "action": action })));
            return Ok(());
        }
        Message::TogglePlayFocus => {
            luau::switching(true);
            queue_toggle(PLAY_GEN.load(Acquire), frame.request);
            return Ok(());
        }
        Message::CancelPlayFocus => {
            CANCEL_SWITCH.store(frame.request, Release);
            return Ok(());
        }
        Message::PrepareTestCopy(_)
        | Message::PrepareSoloCopy(_)
        | Message::PrepareServer { .. }
            if crate::headless::no_shell() =>
        {
            let (dir, solo, server) = match frame.message {
                Message::PrepareTestCopy(dir) => (Some(dir), false, None),
                Message::PrepareSoloCopy(dir) => (Some(dir), true, None),
                Message::PrepareServer { clients, copy } => {
                    (copy, false, Some(renium_ipc::PreparedServer::new(clients)))
                }
                _ => unreachable!(),
            };
            let supported = if solo {
                crate::play_place::can_change()
            } else {
                SERVER_SAVE.load(Relaxed) != 0
            };
            if dir.is_some() && !supported {
                return refuse(request, "this Studio cannot prepare a test copy");
            }
            if luau::play_state() != PlayState::Stopped {
                return refuse(request, "a test session is already running");
            }
            *TEST_COPY.lock().unwrap() = dir.map(|path| (solo, path.into()));
            *crate::launch::PREPARED_SERVER.lock().unwrap() = server;
            return headless_result(request, Ok(()));
        }
        Message::PreparePlay(copies) => {
            if luau::play_state() == PlayState::Stopped {
                TEST_COPY.lock().unwrap().take();
                crate::launch::PREPARED_SERVER.lock().unwrap().take();
                crate::patch::expect(usize::from(*copies));
                if *copies != 0 {
                    luau::bytecode::prepare();
                }
            } else if crate::headless::no_shell() {
                return refuse(request, "a test session is already running");
            }
            return headless_result(request, Ok(()));
        }
        Message::CheckPlay => {
            if !crate::closing::waits() && luau::play_state() == PlayState::Stopped {
                return refuse(request, "no test is starting or running");
            }
            return reply(request, Message::TransactionCommitted);
        }
        Message::StartPlay(mode) => {
            let _one = crate::closing::one_start();
            if crate::closing::waits() || luau::play_state() != PlayState::Stopped {
                return unsupported(frame.request, "a test session is already running");
            }
            if !matches!(mode, PlayMode::Server { .. }) && crate::closing::edit_runs() {
                return refuse(
                    frame.request,
                    "A script is running the edited place itself. End that with RunService:Stop() before you start a test.",
                );
            }
            crate::closing::driven(true);
            crate::launch::PREPARED_SERVER.lock().unwrap().take();
            luau::request_play(*mode);
            return match mode {
                PlayMode::Solo | PlayMode::Here | PlayMode::Run => {
                    luau::bytecode::starting();
                    let action = match mode {
                        PlayMode::Solo => "simulationPlayAction",
                        PlayMode::Here => "simulationPlayFromCameraAction",
                        _ => "simulationRunAction",
                    };
                    if luau::drag_active() {
                        let req = frame.request;
                        luau::submit(
                            req,
                            Job::CancelDrag(luau::AfterDrag(Box::new(move || {
                                if let Err(e) = start_play(req, action) {
                                    luau::fail(req, &e);
                                }
                            }))),
                        );
                        Ok(())
                    } else {
                        start_play(frame.request, action)
                    }
                }
                PlayMode::Server { clients } => {
                    // This process runs neither side of the test. Drop any speculative preparation.
                    crate::patch::expect(0);
                    if crate::headless::no_shell() {
                        let (request, clients) = (frame.request, *clients);
                        SERVER_WAIT.store(request, Release);
                        luau::set_play(request, PlayState::Starting);
                        let end = Instant::now() + AFTER_ANOTHER;
                        if let Err(e) =
                            luau::after_edits(move || start_server(request, clients, end))
                        {
                            server_failed(&e);
                        }
                    } else {
                        luau::submit(frame.request, Job::Server(*clients));
                    }
                    Ok(())
                }
            };
        }
        Message::StopPlay => {
            match luau::play_state() {
                PlayState::Stopped => {
                    return stop_asked(frame.request, Instant::now() + AFTER_ANOTHER);
                }
                PlayState::Stopping => {
                    luau::tell_play(frame.request);
                    return Ok(());
                }
                _ => {}
            }
            return stop_play(frame.request);
        }
        _ => {
            return unsupported(
                frame.request,
                "command not implemented by this bridge build",
            );
        }
    };
    luau::submit(frame.request, job);
    Ok(())
}

fn lua(name: &'static str, args: serde_json::Value) -> Job {
    Job::Lua {
        name,
        args: args.to_string(),
        raw: Raw(Vec::new()),
    }
}

fn open(request: u64, target: &str) -> Result<(), String> {
    if luau::drag_active() {
        let owned = target.to_owned();
        luau::submit(
            request,
            Job::CancelDrag(luau::AfterDrag(Box::new(move || {
                let _ = open_now(request, &owned);
            }))),
        );
        return Ok(());
    }
    open_now(request, target)
}

fn open_now(request: u64, target: &str) -> Result<(), String> {
    // A stick that was out while its place closed still has that place's lock file, and Studio
    // would say that another Studio has the place open.
    remove_own_lock(&format!("{target}.lock"), None);
    // Studio offers the copies in its own folder only.
    let copy = beside(target);
    if copy.exists()
        && let Some(file) = recovery_file(target)
        && obstacle(&file.to_string_lossy()).is_none()
        && std::fs::copy(&copy, file).is_ok()
    {
        let _ = std::fs::remove_file(copy.with_added_extension("lock"));
        let _ = std::fs::remove_file(copy);
    }
    remember_file(target);
    luau::open(request, target).or_else(|e| {
        reply(
            request,
            Message::BackendFault {
                code: code::QT,
                detail: &e,
            },
        )
    })
}

// The window sends these as hints. The headless caller waits for acceptance.
fn headless_result(request: u64, result: Result<(), String>) -> Result<(), String> {
    if !crate::headless::no_shell() {
        return result;
    }
    match result {
        Ok(()) => reply(request, Message::TransactionCommitted),
        Err(e) => refuse(request, &e),
    }
}

fn refuse(request: u64, detail: &str) -> Result<(), String> {
    reply(
        request,
        Message::BackendFault {
            code: code::REQUEST,
            detail,
        },
    )
}

/// Studio's session cookie must reach Roblox hosts only: `https://` to a plain `*.roblox.com`
/// or `*.rbxcdn.com` host name, without user info or port.
fn roblox_url(url: &str) -> bool {
    let rest = url
        .get(..8)
        .filter(|s| s.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..]);
    rest.and_then(|r| r.split(['/', '?', '#']).next())
        .is_some_and(|host| {
            let host = host.to_ascii_lowercase();
            host.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
                && (host.ends_with(".roblox.com") || host.ends_with(".rbxcdn.com"))
        })
}

/// The upload content type the asset API expects for a file extension.
fn mime(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "tga" => "image/tga",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "fbx" => "model/fbx",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "obj" => "model/obj",
        "rbxm" | "rbxmx" => "model/x-rbxm",
        "mp4" => "video/mp4",
        "mov" => "video/mov",
        _ => "application/octet-stream",
    }
}

/// A string Studio keeps through QSettings, empty when unset.
fn studio_setting(name: &str) -> String {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let key = crate::fs::studio_settings_key();
    let name = crate::c16(name);
    let mut buf = [0u16; 64];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes.
    let e = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    let len = if e == 0 { len as usize / 2 } else { 0 };
    String::from_utf16_lossy(&buf[..len])
        .trim_end_matches('\0')
        .into()
}

fn set_studio_setting(name: &str, value: &str) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let key = crate::fs::studio_settings_key();
    let (name, value) = (crate::c16(name), crate::c16(value));
    // SAFETY: NUL-terminated key, name and value; the size includes the terminator.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            value.as_ptr().cast(),
            (value.len() * 2) as u32,
        )
    };
}

/// Studio's own non-secret list of accounts signed in on this machine: `;`-separated
/// `{"<userId>":{"username":…,"profilePicUrl":…}}`. Absent before the first sign-in. The
/// display name is the username until the frontend looks it up.
pub(crate) fn saved_accounts() -> Result<Vec<serde_json::Value>, String> {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let key = crate::c16(r"Software\Roblox\RobloxStudio\LoggedInUsersStore\https:\www.roblox.com");
    let value = crate::c16("users");
    let get = |buf: *mut u16, len: &mut u32| {
        // SAFETY: NUL-terminated names; `buf` holds `len` bytes or is null to size it.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.cast(),
                len,
            )
        }
    };
    let mut len = 0;
    match get(std::ptr::null_mut(), &mut len) {
        0 => {}
        ERROR_FILE_NOT_FOUND => return Ok(Vec::new()),
        e => return Err(format!("LoggedInUsersStore: error {e}")),
    }
    let mut buf = vec![0u16; len as usize / 2];
    let e = get(buf.as_mut_ptr(), &mut len);
    if e != 0 {
        return Err(format!("LoggedInUsersStore: error {e}"));
    }
    let text = String::from_utf16_lossy(&buf[..len as usize / 2]);
    let mut saved = Vec::new();
    for entry in text
        .trim_end_matches('\0')
        .split(';')
        .filter(|e| !e.trim().is_empty())
    {
        let users: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(entry).map_err(|e| format!("LoggedInUsersStore entry: {e}"))?;
        for (id, user) in users {
            let user_id: u64 = id
                .parse()
                .map_err(|_| "LoggedInUsersStore: non-numeric user id")?;
            saved.push(json!({
                "user_id": user_id,
                "username": user["username"],
                "display_name": user["username"],
                "avatar_url": user["profilePicUrl"],
            }));
        }
    }
    Ok(saved)
}

fn unsupported(request: u64, detail: &str) -> Result<(), String> {
    reply(
        request,
        Message::BackendFault {
            code: code::UNSUPPORTED,
            detail,
        },
    )
}

const SERVER_STOP: &str = "cleanupServersAndPlayersAction";

/// Studio enables Stop once it has started a session and disables it the moment it is back in
/// Edit, whoever ended the session: Stop, a script or a plugin. A server test has stopped once
/// every process it launched has exited. A request is answered with the state it enters; later
/// faults and states are unsolicited.
static PLAY_GEN: AtomicU64 = AtomicU64::new(0);
static PLAY_WAIT: std::sync::Mutex<Option<(u64, &'static str)>> = std::sync::Mutex::new(None);
static PLAY_CV: std::sync::Condvar = std::sync::Condvar::new();
/// The start action triggered last, and how long to wait for it. Its session may come from then on, long before
/// Stop is enabled.
static STARTED: std::sync::Mutex<Option<(&'static str, Patience)>> = std::sync::Mutex::new(None);
const STOP: &str = "simulationResetAction";
const PLAY: &str = "simulationPlayAction";
const SWITCH: &str = "simulationToggleAccuratePlaySoloAction";
const LAST_RESORT: std::time::Duration = std::time::Duration::from_secs(60);
/// The same for what waits for the end of another test, whose game may save for half a minute first.
pub(crate) const AFTER_ANOTHER: std::time::Duration = std::time::Duration::from_secs(180);
/// Before a start is asked for again.
const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) fn start_triggered() -> bool {
    STARTED.lock().unwrap().is_some()
}

/// The player of a test goes from one place to another, and Studio is `BETWEEN` the two until it enables
/// Stop for the second, whose first side is seen a moment later.
static CHANGES_PLACE: AtomicU8 = AtomicU8::new(0);
const BETWEEN: u8 = 1;
const COMES: u8 = 2;

fn changes_place() -> bool {
    CHANGES_PLACE.load(Acquire) == BETWEEN
}

/// The next side of a test to be seen is one of the second place, and not of a test that is over.
pub(crate) fn arrives() -> bool {
    CHANGES_PLACE.load(Acquire) != 0
}

/// The player of the test is on its way to another place.
pub(crate) fn leaves() -> bool {
    arrives() || crate::closing::MOVES.load(Acquire)
}

pub(crate) fn arrived() {
    CHANGES_PLACE.store(0, Release);
}

/// Once the client's debugger lets go, read the next test's scripts while the server closes.
pub(crate) fn on_client_closed() {
    if let Some((_, action)) = *PLAY_WAIT.lock().unwrap() {
        read_scripts(action);
    }
}

fn read_scripts(action: &str) {
    crate::frame::make_room();
    crate::patch::read(if action == "simulationRunAction" {
        1
    } else {
        2
    });
}

pub(crate) fn on_play_closed() {
    let _g = PLAY_WAIT.lock().unwrap();
    PLAY_CV.notify_all();
}

pub(crate) fn on_play_accepted() {
    *PLAY_WAIT.lock().unwrap() = None;
    PLAY_CV.notify_all();
}

/// How long the last test may take to start, and what is there of all that has to come before its end: Studio has done
/// what it does for the player's teleports, and its start as a whole, and the test was seen here.
static STARTS: Mutex<Option<(Patience, [bool; 3])>> = Mutex::new(None);

/// A test starts by `action`.
pub(crate) fn test_starts(action: &str) {
    let there = [action == "simulationRunAction", false, false];
    *STARTS.lock().unwrap() = Some((Patience::new(LAST_RESORT, patience::own()), there));
    crate::headless::starting();
}

/// The test ends while a script stands. In the first lines, the player's side gets no further.
pub(crate) fn ends_standing() {
    *STARTS.lock().unwrap() = None;
}

pub(crate) fn test_has(part: usize) {
    if let Some((_, there)) = &mut *STARTS.lock().unwrap() {
        there[part] = true;
    }
}

pub(crate) fn test_seen() -> bool {
    STARTS.lock().unwrap().is_some_and(|(_, there)| there[2])
}

pub(crate) fn starts() -> bool {
    let mut starts = STARTS.lock().unwrap();
    (starts.as_mut()).is_some_and(|(p, there)| *there != [true; 3] && !p.over(patience::own))
}

/// Studio enabled Stop. Main thread.
fn session_started() {
    let _ = CHANGES_PLACE.compare_exchange(BETWEEN, COMES, AcqRel, Relaxed);
    // Studio refuses to go on to a third place before it is in the second.
    crate::closing::moves();
    crate::frame::on_test_starting();
    on_play_accepted();
    let _ = qt::when(STOP, false, session_left);
}

/// Learn of the end of a session that a plugin started.
pub(crate) fn follow_session() {
    let _ = qt::on_main(|| {
        if qt::enabled(STOP) {
            session_started();
        } else {
            let _ = qt::when(STOP, true, session_started);
        }
    });
}

/// Stop retrying an earlier request once the driver gives up on it.
static CANCEL_SWITCH: AtomicU64 = AtomicU64::new(0);

fn queue_toggle(epoch: u64, request: u64) {
    if let Err(e) = qt::on_main(move || toggle_view(epoch, request)) {
        luau::switching(false);
        luau::fail(request, &e);
    }
}

fn retry_toggle(epoch: u64, request: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        queue_toggle(epoch, request);
    });
}

// Studio can accept the action without switching. The server widget follows the
// actual view, even if the change comes in after the next turn of the event loop.
fn switched() -> bool {
    crate::frame::window(&crate::frame::Target::ServerViewport).is_some_and(qt::visible)
        != luau::server_focused()
}

/// Show the other of Play Solo's two views. Studio enables its action once the client is
/// there, a moment after the test starts. Main thread.
fn toggle_view(epoch: u64, request: u64) {
    if PLAY_GEN.load(Acquire) != epoch
        || !matches!(luau::play_mode(), PlayMode::Solo | PlayMode::Here)
    {
        return luau::switching(false);
    }
    if crate::headless::no_shell() && switched() {
        luau::toggle_focus();
        return luau::switching(false);
    }
    if request < CANCEL_SWITCH.load(Acquire) {
        luau::switching(false);
        let _ = reply(request, Message::CancelPlayFocus);
        return;
    }
    match qt::trigger(SWITCH) {
        Err(e) if e.ends_with("disabled right now") => {
            // Studio can leave the switch disabled on the server. In Solo we can
            // only be there after switching away from a live client. Never enable
            // the first switch while the client is still starting.
            if crate::headless::no_shell()
                && luau::server_focused()
                && matches!(luau::play_state(), PlayState::Running(_))
                && qt::enabled(STOP)
                && let Some(action) = qt::action(SWITCH)
            {
                line(format_args!("play: restoring the Client switch"));
                // SAFETY: just found on the main thread.
                unsafe { qt::enable_action(action) };
            }
            retry_toggle(epoch, request);
        }
        Err(e) => {
            luau::switching(false);
            luau::fail(request, &e);
        }
        Ok(()) => {
            let changed = move || {
                if PLAY_GEN.load(Acquire) != epoch {
                    return luau::switching(false);
                }
                if crate::headless::no_shell() && !switched() {
                    return retry_toggle(epoch, request);
                }
                luau::toggle_focus();
                luau::switching(false);
            };
            // Studio hears what this side asks of its view a turn later, and a program asks at once.
            if !crate::headless::on() || qt::on_main(changed).is_err() {
                changed();
            }
        }
    }
}

/// Studio disabled Stop, which Renium has not triggered. It does that when a test ends by itself,
/// and for a moment when another document or the other view comes to the front. Back in Edit, Play
/// is enabled again. Main thread.
fn session_left() {
    if qt::enabled(PLAY) {
        session_ended();
    } else {
        let _ = qt::when(PLAY, true, session_left);
    }
}

/// Studio took a Stop of ours. It takes no start before Play is enabled again. Main thread.
fn session_stopped() {
    *STARTED.lock().unwrap() = None;
    session_left();
}

/// Studio is back in Edit. Main thread.
fn session_ended() {
    crate::headless::test_over();
    *STARTED.lock().unwrap() = None;
    crate::patch::read(0);
    crate::closing::stop_done();
    crate::play_place::forget();
    if crate::closing::moves() && change_place() {
        return;
    }
    arrived();
    if luau::play_state() != PlayState::Stopped {
        PLAY_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        luau::set_play(0, PlayState::Stopped);
    }
}

/// Studio starts the test anew in the place that its player goes to, and says nothing where it can't
/// open that. Main thread.
fn change_place() -> bool {
    CHANGES_PLACE.store(BETWEEN, Release);
    let before = PLAY_GEN.load(Acquire);
    if !luau::change_place() {
        // A Stop came too late for the first place, and goes on until the second one is over as well.
        let stops = luau::play_state() == PlayState::Stopping;
        if stops {
            test_starts(PLAY);
        }
        return stops;
    }
    // A Stop that comes meanwhile has the next number, and waits for that place.
    let epoch = before + 1;
    let _ = PLAY_GEN.compare_exchange(before, epoch, AcqRel, Acquire);
    test_starts(PLAY);
    follow_session();
    std::thread::spawn(move || {
        let waits = move || PLAY_GEN.load(Acquire) == epoch && changes_place();
        let mut patience = Patience::new(LAST_RESORT, patience::own());
        while waits() && !patience.over(patience::own) {
            std::thread::sleep(RETRY / 8);
        }
        if waits() {
            let _ = qt::on_main(move || {
                if waits() {
                    luau::fail(0, "Studio did not open the place that the player went to.");
                    session_ended();
                }
            });
        }
    });
    true
}

/// A test that a script asked for is seen here once it runs. A stop before that is for it as well.
fn stop_asked(request: u64, end: Instant) -> Result<(), String> {
    qt::on_main(move || {
        let _ = if Instant::now() >= end {
            refuse(request, "Studio did not end the test.")
        } else if luau::play_state() != PlayState::Stopped {
            stop_play(request)
        } else if crate::closing::waits() || crate::closing::asked() {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                let _ = stop_asked(request, end);
            });
            Ok(())
        } else {
            unsupported(request, "no test session is running")
        };
    })
}

fn stop_play(request: u64) -> Result<(), String> {
    use std::sync::atomic::Ordering::AcqRel;
    let epoch = PLAY_GEN.fetch_add(1, AcqRel) + 1;
    if matches!(
        luau::play_state(),
        PlayState::Running(PlayMode::Solo | PlayMode::Here)
    ) {
        crate::frame::mark_play_closing();
    }
    let waits = SERVER_WAIT.swap(0, AcqRel) != 0;
    let stops = luau::set_play(request, PlayState::Stopping);
    if waits && !crate::launch::cancel_server() {
        server_ended();
    }
    if !stops {
        return match request {
            0 => Ok(()),
            _ => unsupported(request, "no test session is running"),
        };
    }
    if waits {
        return Ok(());
    }
    on_play_accepted();
    if matches!(luau::play_mode(), PlayMode::Server { .. }) {
        return qt::on_main(move || end_server(epoch, server_end()));
    }
    std::thread::spawn(move || {
        while PLAY_GEN.load(std::sync::atomic::Ordering::Acquire) == epoch
            && luau::play_state() == PlayState::Stopping
        {
            luau::due_threads::end();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    let patience = Patience::new(LAST_RESORT, patience::own());
    qt::on_main(move || end_session(epoch, patience))
}

/// A game saves in its last moment, for which the engine gives it 30 s after Stop. What ends the
/// place ends its test first and waits for any load from Roblox to finish too.
pub(crate) fn after_test(then: impl FnOnce() + Send + 'static) {
    let there = || {
        luau::play_state() != PlayState::Stopped
            || crate::frame::test_there()
            || luau::PLACE_ID.load(Relaxed) != 0 && qt::LOADING_UNIVERSE.load(Acquire)
    };
    if !there() {
        return then();
    }
    if matches!(
        luau::play_state(),
        PlayState::Starting | PlayState::Running(_)
    ) {
        let _ = stop_play(0);
    }
    std::thread::spawn(move || {
        let worked = || patience::Work {
            all: patience::own().all + crate::launch::server_worked().all,
            ..Default::default()
        };
        let limit = SERVER_END + std::time::Duration::from_secs(5);
        let mut patience = Patience::new(limit, worked());
        while there() && !patience.over(worked) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        then();
    });
}

/// EndTest can arrive before the server listens for cleanup. Tell the driver at
/// once and repeat Studio's graceful request if this same test is still there.
pub(crate) fn server_ending() {
    let epoch = PLAY_GEN.load(std::sync::atomic::Ordering::Acquire);
    luau::tell_ending();
    retry_server(epoch, server_end());
}

/// The engine gives `BindToClose` 30 s. A listener that never yields holds up its start for 10 s, and
/// each step of it for one more.
const SERVER_END: std::time::Duration = std::time::Duration::from_secs(45);

fn server_end() -> Patience {
    Patience::new(SERVER_END, crate::launch::server_worked())
}

/// Studio's action asks the server to close everyone. Before the server listens it does
/// nothing, so ask until the server is gone; one without its place yet is ended here. Main thread.
fn end_server(epoch: u64, mut patience: Patience) {
    // Only an explicit Stop may end a server which has not opened its place
    // yet or interrupt a long BindToClose. A script's EndTest is a notice.
    let stop = luau::play_state() == PlayState::Stopping;
    if PLAY_GEN.load(std::sync::atomic::Ordering::Acquire) != epoch {
        return;
    }
    if patience.over(crate::launch::server_worked) {
        if !stop {
            return;
        }
        luau::fail(0, "the server did not end the test, so it was closed");
        if !crate::launch::end_server(true) {
            server_ended();
        }
        return;
    }
    if stop && crate::launch::end_server(false) {
        return;
    }
    let _ = qt::trigger(SERVER_STOP);
    retry_server(epoch, patience);
}

fn retry_server(epoch: u64, patience: Patience) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let _ = qt::on_main(move || end_server(epoch, patience));
    });
}

/// Every process of the server test has exited.
pub(crate) fn server_ended() {
    PLAY_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    luau::set_play(0, PlayState::Stopped);
}

pub(crate) fn test_epoch() -> u64 {
    PLAY_GEN.load(Acquire)
}

/// Studio has put the server test of `epoch` away. If it never asked for the server, the one
/// that was started ahead still waits, and nobody else says that the test is over.
pub(crate) fn test_over(epoch: u64) {
    let (now, state) = (test_epoch(), luau::play_state());
    let starting = now == epoch && state == PlayState::Starting;
    let stopping = now == epoch + 1 && state == PlayState::Stopping;
    if (starting || stopping) && !crate::launch::cancel_server() && starting {
        server_ended();
    }
}

/// Trigger Stop as soon as Studio enables it, and again until the session is over: Studio
/// drops a Stop while the session is still starting (0x2e59050, "already in transition").
/// Not while it asks about script changes: every Stop would ask again, and the answer to one of two
/// questions leaves the other without what Studio needs to take its answer (0x16b1be0).
/// Nothing else ends a session that is still starting: called stopped, it would run on
/// behind the edit view. Main thread.
fn end_session(epoch: u64, mut patience: Patience) {
    if PLAY_GEN.load(std::sync::atomic::Ordering::Acquire) != epoch {
        return;
    }
    let mut again = 500;
    if crate::message_box::stop_waits() {
        again = 30;
    } else if qt::enabled(STOP) {
        if matches!(luau::play_mode(), PlayMode::Solo | PlayMode::Here)
            && !crate::frame::view_closing()
        {
            crate::frame::mark_play_closing();
        }
        let ending = qt::when(STOP, false, session_stopped).and_then(|()| qt::trigger(STOP));
        if let Err(e) = ending {
            return luau::fail(0, &e);
        }
    } else {
        let started = (STARTED.lock().unwrap().as_mut())
            .map(|(action, patience)| (*action, patience.over(patience::own)));
        let late = patience.over(patience::own);
        let none = started.is_none() && !changes_place() || crate::closing::edit_runs();
        if late || none && qt::enabled(PLAY) {
            if !none {
                luau::fail(0, "Studio did not end the test.");
            }
            crate::frame::clear_play_closing();
            return session_ended();
        }
        // Studio may have dropped that start: it does while it tears down the last session, and
        // nothing says so. Asked again, a session comes for certain, and can be ended.
        if let Some((action, true)) = started {
            start_session(action);
        }
        again = 30;
    }
    std::thread::spawn(move || {
        while PLAY_GEN.load(Acquire) == epoch {
            std::thread::sleep(std::time::Duration::from_millis(again));
            // Studio can drop Stop, but a Stop held for the player's start already has a waiter.
            if !crate::closing::stop_pending() {
                let _ = qt::on_main(move || end_session(epoch, patience));
                break;
            }
        }
    });
}

/// Trigger the start `action`; whether Studio had it enabled. Main thread.
fn start_session(action: &'static str) -> bool {
    // Studio goes on with its events while it takes the action, 2 s in a big place. A Stop that
    // comes meanwhile must find the start.
    let coming = (action, Patience::new(RETRY, patience::own()));
    let before = STARTED.lock().unwrap().replace(coming);
    if before.is_none() {
        crate::closing::test_starts(action);
    }
    let taken = qt::trigger(action).is_ok();
    if !taken {
        *STARTED.lock().unwrap() = before;
    }
    taken
}

/// Studio has taken a plugin's start of `action`. As with one of ours, it may drop it, and then holds
/// the test for one that runs. The next start has its own of these: it can be one of the other mode.
pub(crate) fn follow_start(action: &'static str) {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let this = LAST.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
    let end = Instant::now() + AFTER_ANOTHER;
    std::thread::spawn(move || {
        loop {
            let mut patience = Patience::new(RETRY, patience::own());
            while !patience.over(patience::own) {
                std::thread::sleep(RETRY / 8);
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let _ = qt::on_main(move || {
                let waits = Instant::now() < end
                    && LAST.load(Acquire) == this
                    && luau::play_state() == PlayState::Stopped
                    && crate::closing::dropped();
                if waits && !crate::closing::debugged() {
                    start_session(action);
                }
                let _ = tx.send(waits);
            });
            if rx.recv_timeout(end.saturating_duration_since(Instant::now())) != Ok(true) {
                break;
            }
        }
    });
}

// A change during recovery needs another copy. Studio refuses overlapping saves.
fn recovery_busy() -> bool {
    crate::headless::no_shell() && luau::NEEDS_COPY.load(Relaxed) && saver_busy()
}

pub(crate) fn recover_before_play() -> bool {
    if recovery_busy() {
        return false;
    }
    crate::plugins::early_recovery(true);
    true
}

// Stop can withdraw a headless server start until the Edit job takes it.
// The driver's nonzero request number distinguishes a retry from the next test.
static SERVER_WAIT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn server_pending(request: u64) -> bool {
    SERVER_WAIT.load(Acquire) == request
}

pub(crate) fn take_server(request: u64) -> bool {
    SERVER_WAIT
        .compare_exchange(request, 0, AcqRel, Acquire)
        .is_ok()
}

pub(crate) fn server_failed(error: &str) {
    SERVER_WAIT.store(0, Release);
    luau::fail(0, error);
    if !crate::launch::cancel_server() {
        server_ended();
    }
}

fn start_server(request: u64, clients: u8, end: Instant) {
    if !server_pending(request) {
        return;
    }
    if Instant::now() >= end {
        if take_server(request) {
            server_failed("Studio did not start the test within a minute.");
        }
    } else if !recovery_busy() {
        // Let the recovery worker see the pending server before it locks Edit.
        crate::launch::prepare_server(request);
        crate::plugins::early_recovery(true);
        luau::submit(request, Job::Server(clients));
    } else {
        retry_write(move || start_server(request, clients, end));
    }
}

fn start_play(request: u64, action: &'static str) -> Result<(), String> {
    use std::sync::atomic::Ordering::{AcqRel, Acquire};
    let epoch = PLAY_GEN.fetch_add(1, AcqRel) + 1;
    luau::set_play(request, PlayState::Starting);
    *PLAY_WAIT.lock().unwrap() = Some((epoch, action));
    // A request during BindToClose missed both callbacks from the old client.
    if crate::closing::draining_server() {
        on_client_closed();
    }
    std::thread::spawn(move || {
        let asked = Instant::now();
        let mut patience = Patience::new(LAST_RESORT, patience::own());
        // The last game may still save. The minute is for the start.
        let mut late = move || {
            if (crate::frame::play_closing() || crate::closing::draining_server())
                && asked.elapsed() < AFTER_ANOTHER
            {
                patience = Patience::new(LAST_RESORT, patience::own());
            }
            patience.over(patience::own)
        };
        let mut guard = PLAY_WAIT.lock().unwrap();
        let mut again = None;
        while PLAY_GEN.load(Acquire) == epoch && *guard == Some((epoch, action)) {
            if late() {
                *guard = None;
                drop(guard);
                let _ = qt::on_main(move || {
                    if PLAY_GEN.load(Acquire) == epoch && luau::play_state() == PlayState::Starting
                    {
                        luau::fail(0, "Studio did not start the test within a minute.");
                        let _ = stop_play(0);
                    }
                });
                return;
            }
            // Asked for again while Studio already makes it, a session does not always end.
            let begun = again.is_some() && crate::closing::debugged();
            if begun || crate::frame::play_closing() {
                let second = std::time::Duration::from_secs(1);
                guard = PLAY_CV.wait_timeout(guard, second).unwrap().0;
                continue;
            }
            if let Some(limit) = again {
                let mut patience = Patience::new(limit, patience::own());
                while !patience.over(patience::own) {
                    let (g, waited) = PLAY_CV.wait_timeout(guard, limit / 4).unwrap();
                    guard = g;
                    if !waited.timed_out() {
                        break;
                    }
                }
                if PLAY_GEN.load(Acquire) != epoch || *guard != Some((epoch, action)) {
                    break;
                }
            }
            drop(guard);
            // The previous test can still own both DataModels when Play arrives.
            if again.is_none() {
                read_scripts(action);
            }
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let _ = luau::after_edits(move || {
                // Studio may have accepted the start while this retry waited on the UI thread.
                // Re-arming the start watch would replace the watch for the end of the test.
                if PLAY_GEN.load(Acquire) != epoch
                    || luau::play_state() != PlayState::Starting
                    || *PLAY_WAIT.lock().unwrap() != Some((epoch, action))
                {
                    return;
                }
                if !start_triggered() && !recover_before_play() {
                    return;
                }
                let _ = qt::when(STOP, true, session_started);
                let _ = tx.send(start_session(action));
            });
            let taken = loop {
                match rx.recv_timeout(std::time::Duration::from_millis(500)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !late() => (),
                    taken => break taken == Ok(true),
                }
            };
            again = Some(match taken {
                true => RETRY,
                false => std::time::Duration::from_millis(200),
            });
            guard = PLAY_WAIT.lock().unwrap();
        }
    });
    Ok(())
}

/// Studio only says that such a file is read-only (0x1c8db60) and writes nothing.
fn readonly(path: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
}

/// Studio's lock coordinates two Studios. A sync client or another editor can still
/// replace the place, or change the file in place, while headless has it open.
#[derive(Clone, Copy, PartialEq)]
struct Version {
    id: [u32; 3],
    size: [u32; 2],
    written: [u32; 2],
}

fn version(file: &File) -> Option<Version> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open for the call and i receives the file information.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
        return None;
    }
    Some(Version {
        id: [i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow],
        size: [i.nFileSizeHigh, i.nFileSizeLow],
        written: [
            i.ftLastWriteTime.dwHighDateTime,
            i.ftLastWriteTime.dwLowDateTime,
        ],
    })
}

/// The open place's file as Studio last read or wrote it, with the digest of its content.
static ON_DISK: Mutex<Option<(String, Version, Option<u64>)>> = Mutex::new(None);

fn same_place(a: &str, b: &str) -> bool {
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
    if a == b {
        return true;
    }
    let wide = |path: &str| {
        path.strip_prefix(r"\\?\")
            .unwrap_or(path)
            .replace('/', "\\")
            .encode_utf16()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (a, b) = (wide(a), wide(b));
    // SAFETY: both paths are NUL-terminated and live throughout the comparison.
    unsafe { CompareStringOrdinal(a.as_ptr(), -1, b.as_ptr(), -1, 1) == CSTR_EQUAL }
}

// A scanner can hold a Save As lock through all 500 of Qt's attempts to delete it.
static PLACE_LOCKS: Mutex<Vec<(String, [u32; 3])>> = Mutex::new(Vec::new());

pub fn created_lock(path: String, lock: &File) {
    // With a private USERPROFILE, Studio's LocalAppData can differ from ours.
    // Take the path Studio locked for this server, only during its save.
    if let Some(place) = path.strip_suffix(".lock")
        && let Some(server) = TEST_FILE.lock().unwrap().as_mut()
        && Path::new(place).ends_with(&*server)
    {
        *server = place.into();
    }
    if let Some(v) = version(lock) {
        PLACE_LOCKS.lock().unwrap().push((path, v.id));
    }
}

pub fn removed_lock(path: &str) {
    PLACE_LOCKS.lock().unwrap().retain(|(p, _)| p != path);
}

fn retry_locks() {
    let locks = std::mem::take(&mut *PLACE_LOCKS.lock().unwrap());
    for (path, id) in locks {
        remove_own_lock(&path, Some(id));
    }
}

// Check the owner as well as the file identity. Someone could have rewritten the lock
// in place. Delete through the same exclusive handle so the check cannot race a rename.
fn remove_own_lock(path: &str, id: Option<[u32; 3]>) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Foundation::GENERIC_READ;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let ours = std::process::id().to_string();
    if let Ok(file) = File::options()
        .access_mode(DELETE | GENERIC_READ)
        .share_mode(0)
        .open(path)
        && id.is_none_or(|id| version(&file).is_some_and(|v| v.id == id))
        && std::io::read_to_string((&file).take(16)).is_ok_and(|s| s.lines().next() == Some(&ours))
    {
        let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the disposition and file stay live through the call.
        unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const delete).cast(),
                size_of_val(&delete) as u32,
            );
        }
    }
}

#[test]
fn retry_leaves_a_replaced_or_rewritten_place_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.rbxl.lock");
    let path = path.to_str().unwrap();
    let ours = format!("{}\n", std::process::id());
    std::fs::write(path, &ours).unwrap();
    let first = on_disk(path).unwrap().id;
    std::fs::rename(path, dir.path().join("old")).unwrap();
    std::fs::write(path, &ours).unwrap();
    remove_own_lock(path, Some(first));
    let second = on_disk(path).unwrap().id;
    std::fs::write(path, "0\n").unwrap();
    remove_own_lock(path, Some(second));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "0\n");
    std::fs::write(path, ours).unwrap();
    remove_own_lock(path, Some(second));
    assert!(!std::path::Path::new(path).exists());
}

fn on_disk(path: &str) -> Option<Version> {
    use std::os::windows::fs::OpenOptionsExt;
    version(&File::options().access_mode(0).open(path).ok()?)
}

/// The file with the digest of its content, or without if that changes or nobody can read it. Its date
/// may change meanwhile: a scanner or sync client can set it right after a save.
fn content(path: &str) -> Option<(Version, Option<u64>)> {
    let first = on_disk(path)?;
    let mut before = None;
    for _ in 0..10 {
        let read = File::open(path).and_then(|f| Ok((renium_ipc::digest(&f)?, version(&f))));
        let Ok((read, Some(now))) = read else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };
        if now == first || before == Some(read) {
            return Some((now, Some(read)));
        }
        if before.replace(read).is_some() {
            break;
        }
    }
    Some((first, None))
}

fn remember_file(path: &str) {
    if crate::headless::no_shell() {
        *ON_DISK.lock().unwrap() = content(path).map(|(v, read)| (path.to_owned(), v, read));
    }
}

/// Whether this is what Studio last read or wrote there.
fn as_it_was(path: &str, file: &File) -> bool {
    matches!(&*ON_DISK.lock().unwrap(), Some((name, _, Some(read)))
        if same_place(name, path) && renium_ipc::digest(file).is_ok_and(|d| d == *read))
}

const CHANGED: &str = "the place changed on disk. Save to a different path to keep both versions";

#[derive(Clone, Copy)]
enum Destination {
    Unknown,
    New,
    Created([u32; 3]),
    Existing(Version),
    Changed,
}

fn destination(path: &str) -> Destination {
    if !crate::headless::no_shell() {
        return if std::path::Path::new(path).exists() {
            Destination::Unknown
        } else {
            Destination::New
        };
    }
    let mut current = on_disk(path);
    // Of a file that somebody deleted there is no other version to keep, nor of one that only got
    // another date or was written again as it was, by a sync client or git.
    if let Some(now) = current
        && let Some((name, was, read)) = &*ON_DISK.lock().unwrap()
        && now != *was
        && same_place(name, path)
    {
        if now.size != was.size || read.is_none() {
            return Destination::Changed;
        }
        match content(path) {
            Some((_, again)) if again != *read => return Destination::Changed,
            again => current = again.map(|(v, _)| v),
        }
    }
    current.map_or(Destination::New, Destination::Existing)
}

/// Two Save As requests can both see an unused name. Only the one that
/// created the file may remove an incomplete write.
pub fn creating(path: &str) -> bool {
    let saving = SAVING.lock().unwrap();
    saving
        .as_ref()
        .is_some_and(|s| matches!(s.to, Destination::New) && s.targets(path))
}

pub fn created(file: &File) {
    if let Some(s) = SAVING.lock().unwrap().as_mut()
        && let Some(v) = version(file)
    {
        s.to = Destination::Created(v.id);
    }
}

/// Wait out an open writer before taking the stamp for each rename attempt.
/// MoveFileExW needs us to close the target too, even with FILE_SHARE_DELETE.
pub fn replacing(to: &str) -> Result<(), u32> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_EXISTS, ERROR_SHARING_VIOLATION},
        Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ},
    };
    let mut saving = SAVING.lock().unwrap();
    if let Some(s) = saving.as_mut()
        && s.targets(to)
    {
        let file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(to);
        match (file, s.to) {
            (Ok(f), Destination::Existing(v)) if version(&f) == Some(v) || as_it_was(to, &f) => {
                return Ok(());
            }
            (Err(e), _) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                return Err(ERROR_SHARING_VIOLATION);
            }
            _ => {}
        }
        s.to = Destination::Changed;
        return Err(ERROR_FILE_EXISTS);
    }
    Ok(())
}

/// The save the engine is doing.
struct Saving {
    started: Instant,
    action: &'static str,
    /// The file it writes, once known.
    path: Option<String>,
    to: Destination,
    /// Its file dialog waits on the user.
    asking: bool,
    /// How it ended: written, or cancelled, refused or failed.
    done: Option<bool>,
    /// When an error in Output named the file.
    error: Option<std::time::Instant>,
    /// Asked for once more meanwhile, or for Save As.
    again: Vec<(u64, bool)>,
}

static SAVING: Mutex<Option<Saving>> = Mutex::new(None);
static SAVED: std::sync::Condvar = std::sync::Condvar::new();

impl Saving {
    fn targets(&self, path: &str) -> bool {
        self.path.as_ref().is_some_and(|p| same_place(p, path))
    }
}

pub fn saving() -> bool {
    SAVING.lock().unwrap().is_some()
}

/// Whether this names the file that the engine writes the place to now.
pub fn names_saved(text: &str) -> bool {
    let saving = SAVING.lock().unwrap();
    let to = saving.as_ref().and_then(|s| s.path.as_deref());
    to.is_some_and(|p| text.replace('/', "\\").contains(&p.replace('/', "\\")))
}

fn save_ends(written: bool) {
    if let Some(s) = SAVING.lock().unwrap().as_mut() {
        s.done.get_or_insert(written);
        SAVED.notify_all();
    }
}

/// The engine asks for a file to write. True when it is for the place being saved.
pub fn save_asks(filter: &str) -> bool {
    let mut saving = SAVING.lock().unwrap();
    let place = saving.as_mut().filter(|_| filter.contains(".rbxl"));
    if let Some(s) = place {
        s.asking = true;
        return true;
    }
    false
}

/// The answer to it: a path, or nothing when the user cancelled.
pub fn save_asked(path: &mut String) {
    if let Some(s) = SAVING.lock().unwrap().as_mut() {
        s.asking = false;
        s.to = destination(path);
        if matches!(s.to, Destination::Changed) {
            path.clear();
        }
        s.done = (path.is_empty() || readonly(path)).then_some(false);
        s.path = Some(path.to_owned()).filter(|p| !p.is_empty());
        if s.path.is_some() {
            CHOSEN.lock().unwrap().clone_from(&s.path);
        }
        SAVED.notify_all();
    }
}

/// The file the user chose for the open place.
static CHOSEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn opened() {
    *CHOSEN.lock().unwrap() = None;
    crate::fs::COPY.lock().unwrap().clear();
}

/// A place from a recovery copy: Studio asks for a file at every save, also when it has one.
pub fn save_chosen() -> Option<String> {
    let path = SAVING.lock().unwrap().as_ref()?.path.clone()?;
    (CHOSEN.lock().unwrap().as_ref() == Some(&path)).then_some(path)
}

/// The engine tells the user that it could not write the file (displayLocalSaveResult, 0x7c70b10):
/// the attempt is over, and the next one may start.
pub fn save_failed() {
    save_ends(false);
}

/// An error in Output: Studio began its recovery copy between the look at it and the save, which is to
/// come again.
pub fn save_waits(text: &str) -> bool {
    let saving = SAVING.lock().unwrap();
    let key = "Studio.App.LocalSaveHelper.AutoSaveInProgress";
    let refused = saving
        .as_ref()
        .filter(|_| crate::texts::says(text, key, "auto save is in progress"));
    refused.map(save_later).is_some()
}

/// An error in Output: the file being saved, if it names that. When another Studio has that file
/// open, this is all that the engine tells.
pub fn save_error(text: &str) -> Option<String> {
    let mut saving = SAVING.lock().unwrap();
    let about = saving.as_mut().filter(|s| {
        let name = s.path.as_deref().and_then(|p| p.rsplit(['/', '\\']).next());
        name.is_some_and(|n| text.contains(n))
    });
    about.and_then(|s| {
        s.error = Some(std::time::Instant::now());
        s.path.clone()
    })
}

/// What keeps the disk from taking the place, where Studio blames the rights or another Studio.
/// Asked for as soon as a save fails: on a full disk Studio clears its caches right after it.
pub fn obstacle(file: &str) -> Option<String> {
    use std::{fs::metadata, path::Path};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder = Path::new(file).parent()?.to_str()?;
    if !Path::new(folder).is_dir() {
        return Some(format!(
            "The folder {folder} is not there any more. Connect its drive again, or save the place \
             somewhere else with File > Save to File As."
        ));
    }
    let size = |file: &str| metadata(file).map_or(0, |m| m.len());
    let place = luau::document_path().unwrap_or_default();
    let (needed, mut free) = (size(file).max(size(&place)).max(16 << 20), u64::MAX);
    let wide: Vec<u16> = folder.encode_utf16().chain([0]).collect();
    // SAFETY: a terminated path and one number to write; the other two are optional.
    unsafe {
        let none = std::ptr::null_mut();
        GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, none, none);
    }
    (free < needed).then(|| {
        format!(
            "The disk has too little room for the place: {:.1} MB are free in {folder}. Make room \
             there, or save the place on another disk with File > Save to File As.",
            free as f64 / 1e6
        )
    })
}

/// The status bar's text. The same function says there that a place is saved, with its file.
pub fn status(text: &str) {
    if names_saved(text) {
        save_ends(true);
    }
}

/// Save through the engine's own action on the main thread. It writes asynchronously, asks for a
/// file itself when the place has none, and tells how it ended. The file itself must be left
/// alone: the engine opens a new one again to compare it (0x1cb3850), and Windows refuses to
/// replace an old one, while anybody else has it open.
fn save(request: u64, save_as: bool) {
    follow_save(request, save_as, true);
}

/// Save in the question that Studio asks at a close: it saves by itself. A place without a file
/// goes to Roblox.
pub fn closing_saves() {
    if luau::document_path().is_some() && !saving() {
        follow_save(0, false, false);
    }
}

/// Studio frees these with their place.
pub(crate) fn forget_document() {
    SAVER.store(0, Relaxed);
    TEST_SERVICE.store(0, Relaxed);
    RECOVERING.store(false, Release);
}

/// The place is about to go. While Studio still writes a copy of it, `once_saved` waits for that.
pub(crate) fn closes() {
    if !saver_busy() {
        forget_document();
    }
}

/// Closed, so nothing of it is being saved: a file that was published meanwhile went to Roblox.
pub fn place_closed() {
    retry_locks();
    forget_document();
    if let Some(s) = SAVING.lock().unwrap().as_mut()
        && s.done.is_none()
    {
        s.path = None;
        s.done = Some(false);
        SAVED.notify_all();
    }
}

/// See `Saver` in renium-prep.
#[derive(Clone, Copy, serde::Deserialize)]
pub struct Saver {
    recovery_queue: Option<(usize, usize)>,
    recovery_mode: Option<usize>,
    recovery_zstd: Option<[usize; 4]>,
    zstd_cpu: Option<[[usize; 2]; 2]>,
    server_file: Option<[usize; 2]>,
    save: (usize, usize),
    busy: usize,
    bytes: (usize, usize),
    copy: Option<(usize, usize)>,
    upload: Option<(usize, usize)>,
    gives_way: Option<GivesWay>,
    kind: usize,
    there: usize,
}

/// See `GivesWay` in renium-prep.
#[derive(Clone, Copy, serde::Deserialize)]
struct GivesWay {
    refuse: usize,
    failed: (usize, usize),
    forget: usize,
}

static RULE: std::sync::OnceLock<Saver> = std::sync::OnceLock::new();
/// Studio's object that writes this place into files, once it did.
static SAVER: AtomicUsize = AtomicUsize::new(0);
static SAVE: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static COPY: AtomicUsize = AtomicUsize::new(0);
static UPLOAD: AtomicUsize = AtomicUsize::new(0);
static QUEUE: AtomicUsize = AtomicUsize::new(0);
static RECOVERY_MODE: AtomicUsize = AtomicUsize::new(0);
static COMPRESS: AtomicUsize = AtomicUsize::new(0);
static LOCAL_FILE: std::sync::OnceLock<std::ops::Range<usize>> = std::sync::OnceLock::new();
static SERVER_FILE: std::sync::OnceLock<std::ops::Range<usize>> = std::sync::OnceLock::new();
static COPY_BYTES: AtomicBool = AtomicBool::new(false);
pub(crate) static RECOVERING: AtomicBool = AtomicBool::new(false);
/// Whether the timer fired for an edit since the last recovery.
pub(crate) static AFTER_EDIT: AtomicBool = AtomicBool::new(false);
/// How long the last recovery copy kept everybody else from the place, in ms.
pub(crate) static COPY_MS: AtomicU64 = AtomicU64::new(0);
/// The recovery copy at work was broken off for somebody.
static GAVE_WAY: AtomicBool = AtomicBool::new(false);
/// Since when a recovery copy has the place.
static COPIES: crate::task::Local<Instant> = crate::task::Local::new();

static NUMBERS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn install_numbers(base: usize, sites: [u32; 4]) {
    let at = if !sites.contains(&0) {
        sites.map(|v| base + v as usize)
    } else if crate::fixed::known() {
        [0x4b1e100, 0x4b25740, 0x4b1e840, 0x4b1e510].map(crate::fixed::at)
    } else {
        return;
    };
    let writers = [numbers::<0>, numbers::<1>, numbers::<2>, numbers::<3>];
    for ((at, write), old) in at.into_iter().zip(writers).zip(&NUMBERS) {
        // SAFETY: prep checked the four encodings, buffer layout and 15-byte prologues.
        unsafe { crate::frame::detour(at, 15, write as usize, old) };
    }
}

/// Studio appends one byte at a time, most significant bytes of all values
/// first. It usually already has space for the whole column.
unsafe extern "C-unwind" fn numbers<const K: usize>(
    out: *mut [usize; 3],
    values: *const [usize; 2],
) -> usize {
    type Write = unsafe extern "C-unwind" fn(*mut [usize; 3], *const [usize; 2]) -> usize;
    // SAFETY: the matched writers receive a byte buffer and a separate vector
    // of 32- or 64-bit values. Leave growth and empty vectors to Studio.
    unsafe {
        let [base, len, cap] = *out;
        let [first, end] = *values;
        let bytes = end - first;
        if bytes == 0
            || bytes > cap - len
            || !(COPY_BYTES.load(Acquire) || crate::launch::saving_server())
        {
            return std::mem::transmute::<usize, Write>(NUMBERS[K].load(Acquire))(out, values);
        }
        let dst =
            std::slice::from_raw_parts_mut((base + len) as *mut std::mem::MaybeUninit<u8>, bytes);
        let n = bytes / if K == 3 { 8 } else { 4 };
        if K == 3 {
            let src = std::slice::from_raw_parts(first as *const i64, n);
            columns(dst, src, |v| ((v << 1) ^ (v >> 63)) as u64);
        } else {
            let src = std::slice::from_raw_parts(first as *const u32, n);
            columns(dst, src, |v| {
                u64::from(match K {
                    0 => v.rotate_left(1),
                    1 => v,
                    _ => (v << 1) ^ ((v as i32 >> 31) as u32),
                })
            });
        }
        (*out)[1] += bytes;
        n
    }
}

fn columns<T: Copy>(dst: &mut [std::mem::MaybeUninit<u8>], src: &[T], encode: impl Fn(T) -> u64) {
    for (i, column) in dst.chunks_exact_mut(src.len()).rev().enumerate() {
        for (byte, &value) in column.iter_mut().zip(src) {
            byte.write((encode(value) >> (8 * i)) as u8);
        }
    }
}

pub fn watch_saver(base: usize, rule: Saver) {
    let _ = RULE.set(rule);
    let hook = |(at, prologue), function, original| {
        // SAFETY: functions located by prep for this image, with their prologues.
        unsafe { crate::frame::detour(base + at, prologue, function, original) };
    };
    hook(rule.save, save_place as *const () as usize, &SAVE);
    hook(rule.bytes, place_bytes as *const () as usize, &BYTES);
    if let Some(copy) = rule.copy {
        hook(copy, copy_place as *const () as usize, &COPY);
    }
    if let Some(upload) = rule.upload {
        hook(upload, upload_place as *const () as usize, &UPLOAD);
    }
    if crate::headless::no_shell()
        && let Some(queue) = rule.recovery_queue
    {
        hook(queue, queue_recovery as *const () as usize, &QUEUE);
        if let Some(at) = rule.recovery_mode {
            let mode = recovery_mode as *const () as usize;
            // SAFETY: prep found the timer's call to the test mode getter.
            unsafe { crate::frame::redirect_call(base, base + at, mode, &RECOVERY_MODE) };
        }
        if let Some([at, n, start, end]) = rule.recovery_zstd {
            let _ = LOCAL_FILE.set(base + start..base + end);
            if let Some([start, end]) = rule.server_file
                && crate::speed::Speed::ServerCopy.on()
            {
                let _ = SERVER_FILE.set(base + start..base + end);
            }
            if let Some(way) = rule.gives_way {
                hook(way.failed, copy_failed as *const () as usize, &FAILED);
                REFUSE.store(base + way.refuse, Relaxed);
                FORGET.store(base + way.forget, Relaxed);
            }
            hook((at, n), compress as *const () as usize, &COMPRESS);
        }
    }
}

/// See `ServerTest` in renium-prep.
#[derive(Clone, Copy, serde::Deserialize)]
pub struct ServerTest {
    asked: (usize, usize),
    failed: usize,
    save: (usize, usize),
}

static TEST_FAILED: AtomicUsize = AtomicUsize::new(0);
static TEST_ASKED: AtomicUsize = AtomicUsize::new(0);
static SERVER_SAVE: AtomicUsize = AtomicUsize::new(0);
/// Studio's object that has the tests which are asked for, while this place is open.
static TEST_SERVICE: AtomicUsize = AtomicUsize::new(0);
/// It is about to start one, and whether that has already failed.
static TEST_BEGINS: AtomicBool = AtomicBool::new(false);
static NO_SERVER: AtomicBool = AtomicBool::new(false);
static TEST_COPY: Mutex<Option<(bool, PathBuf)>> = Mutex::new(None);
static TEST_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn take_test_copy(solo: bool) -> Option<PathBuf> {
    TEST_COPY
        .lock()
        .unwrap()
        .take_if(|(for_solo, _)| *for_solo == solo)
        .map(|(_, dir)| dir)
}

pub fn watch_server_test(base: usize, rule: ServerTest) {
    TEST_FAILED.store(base + rule.failed, Relaxed);
    let hook = |(at, prologue), function, original| {
        // SAFETY: functions located by prep for this image, with their prologues.
        unsafe { crate::frame::detour(base + at, prologue, function, original) };
    };
    hook(rule.asked, test_asked as *const () as usize, &TEST_ASKED);
    hook(rule.save, server_saved as *const () as usize, &SERVER_SAVE);
}

unsafe extern "C-unwind" fn test_asked(service: usize, request: usize) -> usize {
    type Asked = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    TEST_SERVICE.store(service, Relaxed);
    NO_SERVER.store(false, Relaxed);
    TEST_BEGINS.store(true, Relaxed);
    // SAFETY: Studio's own function, as it was called.
    let result =
        unsafe { std::mem::transmute::<usize, Asked>(TEST_ASKED.load(Relaxed))(service, request) };
    TEST_BEGINS.store(false, Relaxed);
    if NO_SERVER.swap(false, Relaxed) {
        test_failed();
    }
    result
}

/// Without a place there is no server. Studio leaves it at a dialog: the call for the test went on
/// waiting, and with it every later one until the place was closed.
unsafe extern "C-unwind" fn server_saved(action: usize) -> bool {
    type Saved = unsafe extern "C-unwind" fn(usize) -> bool;
    let copy = take_test_copy(false);
    if copy.is_some() {
        *TEST_FILE.lock().unwrap() = Some(crate::launch::server_file());
    }
    // SAFETY: Studio's own function, as it was called.
    let saved = unsafe { std::mem::transmute::<usize, Saved>(SERVER_SAVE.load(Relaxed))(action) };
    let saved = copy.map_or(saved, |dir| {
        let place = TEST_FILE.lock().unwrap().take();
        saved && place.is_some_and(|p| p.is_absolute() && crate::launch::change_test_copy(&p, &dir))
    });
    if !saved {
        // What starts the test can still be at work around this. The end of the test frees it.
        if TEST_BEGINS.load(Relaxed) {
            NO_SERVER.store(true, Relaxed);
        } else {
            test_failed();
        }
    }
    saved
}

/// Only for a task of Studio's, as both of the above are.
fn test_failed() {
    let service = TEST_SERVICE.load(Relaxed);
    if service != 0 {
        type Failed = unsafe extern "C-unwind" fn(usize);
        // SAFETY: Studio's own function for it, which goes to the main thread by itself. It does
        // nothing if no call waits, such as after Studio's own button.
        unsafe { std::mem::transmute::<usize, Failed>(TEST_FAILED.load(Relaxed))(service) }
    }
}

// Zstd queries three CPUID leaves per compression context. In a VM that can
// cost more than compressing a small chunk. It uses only bits 3 and 8 of leaf 7 EBX.
fn cache_zstd_features(base: usize) {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    if !crate::speed::Speed::ZstdCpu.on() || __cpuid(0).eax < 7 {
        return;
    }
    let [a, b, c, d] = __cpuid_count(7, 0).ebx.to_le_bytes();
    let join = crate::launch::test_server() || luau::player();
    let [first, query] = match RULE.get().and_then(|r| r.zstd_cpu) {
        Some(sites) => sites[usize::from(join)].map(|site| base + site),
        None if crate::fixed::known() => {
            // Older manifests.
            if join {
                [0x8b57419, 0x8b5743f]
            } else {
                [0x8b53650, 0x8b53691]
            }
            .map(crate::fixed::at)
        }
        None => return,
    };
    // SAFETY: prep checked the three Zstd queries. Supply the actual leaf
    // 7 flags in EBX and resume just after that query. The first leaves
    // EAX zero so Zstd skips leaf 1. Keep the allocator stores.
    unsafe {
        if crate::net::patch_code(query, &[0xbb, a, b, c, d, 0xeb, 8]) {
            crate::net::patch_code(first, &[0x90, 0x90]);
        }
    }
}

/// A test can wait for both the recovery copy and its own place. Only speed up
/// those two writes, even when another serializer runs alongside them.
unsafe extern "C-unwind" fn compress(
    dst: usize,
    cap: usize,
    src: usize,
    len: usize,
    mut level: i32,
) -> usize {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let copy = COPY_BYTES.load(Acquire);
    let server = SERVER_FILE
        .get()
        .filter(|_| level == 9 && crate::launch::saving_server());
    if level == 9 && (copy || server.is_some()) {
        let mut frames = [std::ptr::null_mut(); 8];
        // SAFETY: eight writable entries.
        let n =
            unsafe { RtlCaptureStackBackTrace(1, 8, frames.as_mut_ptr(), std::ptr::null_mut()) };
        let file = LOCAL_FILE.get().unwrap();
        if frames[..n as usize].iter().any(|&p| {
            copy && file.contains(&(p as usize))
                || server.is_some_and(|s| s.contains(&(p as usize)))
        }) {
            let long =
                |since: Instant| since.elapsed().as_millis() as u64 >= crate::plugins::LONG_COPY_MS;
            let refuse = REFUSE.load(Relaxed);
            let since = COPIES.get(|since| *since);
            if since.is_some_and(long) && refuse != 0 && crate::plugins::copy_gives_way() {
                GAVE_WAY.store(true, Relaxed);
                type Refuse = unsafe extern "C-unwind" fn(*const std::ffi::c_char);
                // SAFETY: Studio's own exception, as its chunk writer throws around this call. Both
                // that and the job above it clean up behind one.
                unsafe {
                    std::mem::transmute::<usize, Refuse>(refuse)(c"the place is wanted".as_ptr())
                };
            }
            level = if copy && crate::headless::no_shell()
                || luau::play_state() == PlayState::Starting
            {
                1
            } else {
                3
            };
        }
    }
    type Compress = unsafe extern "C-unwind" fn(usize, usize, usize, usize, i32) -> usize;
    // SAFETY: Studio's own compressor and buffers.
    unsafe {
        std::mem::transmute::<usize, Compress>(COMPRESS.load(Relaxed))(dst, cap, src, len, level)
    }
}

static REFUSE: AtomicUsize = AtomicUsize::new(0);
static FORGET: AtomicUsize = AtomicUsize::new(0);
static FAILED: AtomicUsize = AtomicUsize::new(0);

/// Tells Output that the place could not be copied, which is no news where the copy gave way.
unsafe extern "C-unwind" fn copy_failed() {
    if !GAVE_WAY.load(Relaxed) {
        // SAFETY: Studio's own function, as it was called.
        unsafe {
            std::mem::transmute::<usize, unsafe extern "C-unwind" fn()>(FAILED.load(Relaxed))()
        }
    }
}

type Save = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

// A plugin can change Edit during Solo or Run. For that copy let the timer see
// Edit as stopped. Studio can still skip its regular scan during the test.
unsafe extern "C-unwind" fn recovery_mode(studio: usize) -> u32 {
    if AFTER_EDIT.load(Acquire) {
        return 0;
    }
    type Mode = unsafe extern "C-unwind" fn(usize) -> u32;
    // SAFETY: the original getter with Studio's argument.
    unsafe { std::mem::transmute::<usize, Mode>(RECOVERY_MODE.load(Acquire))(studio) }
}

// The saver is still idle between the timer queuing recovery and its worker
// reaching save_place. Don't let another Save or Play overtake it there.
unsafe extern "C-unwind" fn queue_recovery(
    queue: usize,
    out: usize,
    name: usize,
    task: usize,
) -> usize {
    RECOVERING.store(true, Release);
    // SAFETY: the original queue, with Studio's arguments.
    unsafe { std::mem::transmute::<usize, Save>(QUEUE.load(Relaxed))(queue, out, name, task) }
}

/// The request of a save whose next bytes only tell whether anything changed since the last recovery
/// copy. Studio goes from thread to thread within a save.
static COMPARES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn save_place(
    saver: usize,
    out: usize,
    request: usize,
    d: usize,
) -> usize {
    SAVER.store(saver, Relaxed);
    // SAFETY: Studio's own function, as it was called.
    unsafe {
        let kind = *((request + RULE.get().unwrap().kind) as *const u32);
        let shell = !crate::headless::no_shell();
        let for_play = kind == 0 && !shell && luau::play_state() == PlayState::Starting;
        if for_play {
            crate::play_place::before_recovery();
            if crate::speed::Speed::ServerRecovery.on() {
                crate::launch::before_recovery();
            }
        }
        // Save removes the last recovery file but Studio remembers its contents.
        // Undo back to those contents must still write a new copy.
        // After an edit, write directly as we do before Play. Only the regular
        // timer needs to serialize the place to find out whether it changed.
        let compare = kind == 0
            && (shell
                || !for_play
                    && !AFTER_EDIT.swap(false, Acquire)
                    && crate::fs::last_copy().is_some());
        COMPARES.store(if compare { 0 } else { request }, Relaxed);
        let started = Instant::now();
        // Even a skipped recovery ends here, and one that throws. The later task that reports
        // its result to the editor can stay suspended when Play starts.
        let _end = luau::Defer(|| {
            let _ = COMPARES.compare_exchange(request, 0, Relaxed, Relaxed);
            if kind == 0 {
                let slow = started.elapsed().as_millis() >= 100;
                RECOVERING.store(false, Release);
                if GAVE_WAY.swap(false, Relaxed) {
                    crate::plugins::copy_again();
                }
                // Edit can already be asleep when the recovery worker frees the
                // buffers it serialized the place into. Return their pages here.
                if slow && !shell && luau::play_state() == PlayState::Stopped {
                    crate::holes::collect();
                }
            }
        });
        let result = std::mem::transmute::<usize, Save>(SAVE.load(Relaxed))(saver, out, request, d);
        // Studio would show the user a failure. It says nothing of a copy that wasn't needed.
        if kind == 0 && GAVE_WAY.load(Relaxed) {
            if *((out + 0x38) as *const u8) != 0 {
                type Forget = unsafe extern "C-unwind" fn(usize);
                std::mem::transmute::<usize, Forget>(FORGET.load(Relaxed))(out + 8);
            }
            *(out as *mut u32) = 1;
            *((out + 4) as *mut u8) = 1;
            *((out + 0x38) as *mut u8) = 0;
        }
        result
    }
}

/// Only the second serialization reaches the file. The first compares against
/// the last recovery and can be empty when there's nothing to compare with.
unsafe extern "C-unwind" fn place_bytes(
    saver: usize,
    out: usize,
    request: usize,
    d: usize,
) -> usize {
    // SAFETY: Studio's own function, as it was called, and the result it leaves in `out`.
    unsafe {
        if COMPARES
            .compare_exchange(request, 0, Relaxed, Relaxed)
            .is_ok()
        {
            let there = RULE.get().unwrap().there;
            std::ptr::write_bytes(out as *mut u8, 0, there + 0x40);
            *(out as *mut u32) = 1;
            *((out + there) as *mut u8) = 1;
            return out;
        }
        // The saver accepts one writer. A recovery in the queue can still
        // overlap a manual save, so use the request whose bytes it needs.
        let kind = *((request + RULE.get().unwrap().kind) as *const u32);
        COPY_BYTES.store(kind == 0, Release);
        let _end = luau::Defer(|| COPY_BYTES.store(false, Release));
        std::mem::transmute::<usize, Save>(BYTES.load(Relaxed))(saver, out, request, d)
    }
}

/// The place is locked here. The file gets everything changed since the save was asked for,
/// which can be seconds ago in a big place or during a recovery copy.
unsafe extern "C-unwind" fn copy_place(job: usize, out: usize, place: usize) -> usize {
    type Copy = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;
    // SAFETY: Studio's own function, as it was called, with the request its job points to.
    unsafe {
        let request = *((job + 8) as *const usize);
        let kind = *((request + RULE.get().unwrap().kind) as *const u32);
        if kind != 0 && saving() {
            luau::saving();
        }
        let copy = || std::mem::transmute::<usize, Copy>(COPY.load(Relaxed))(job, out, place);
        if kind != 0 {
            return copy();
        }
        let started = Instant::now();
        let _end = luau::Defer(|| {
            let gave_way = GAVE_WAY.load(Relaxed);
            let ms = started.elapsed().as_millis() as u64;
            let took = match (gave_way, COPY_MS.load(Relaxed)) {
                (false, _) => ms,
                // Nobody knows yet how long a whole one takes.
                (true, 0) => ms * 2,
                (true, last) => last.max(ms),
            };
            COPY_MS.store(took, Relaxed);
            line(format_args!(
                "recovery: the place was kept for {ms} ms, gave way: {gave_way}"
            ));
        });
        COPIES.with(started, copy).0
    }
}

/// Studio first asks Roblox who edits the place and sends its new parts, so this can be seconds after
/// somebody asked to publish.
unsafe extern "C-unwind" fn upload_place(
    serializer: usize,
    place: usize,
    url: usize,
    from: usize,
    done: usize,
) -> usize {
    type Upload = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize) -> usize;
    luau::uploading();
    // SAFETY: Studio's own function, as it was called.
    unsafe {
        std::mem::transmute::<usize, Upload>(UPLOAD.load(Relaxed))(
            serializer, place, url, from, done,
        )
    }
}

/// Studio accepts one save at a time. While it removes the previous test's
/// DataModels, even a successful write can lose the file sync metadata.
fn saver_busy() -> bool {
    if RECOVERING.load(Acquire) || crate::headless::no_shell() && crate::frame::play_closing() {
        return true;
    }
    let saver = SAVER.load(Relaxed);
    // SAFETY: a byte of the object, which lives as long as its place is open.
    saver != 0
        && unsafe { AtomicBool::from_ptr((saver + RULE.get().unwrap().busy) as *mut bool) }
            .load(Acquire)
}

/// Goes on when Studio has written what it is writing.
pub(crate) fn once_saved(then: impl FnOnce() + Send + 'static) {
    retry_write(move || {
        if saver_busy() {
            once_saved(then)
        } else {
            then()
        }
    });
}

const SAVE_AS: &str = "fileSaveAsAction";

fn trigger_save(action: &'static str) -> Result<(), String> {
    if !saver_busy() {
        // With Team Create Studio hides Save As and offers a copy of what Roblox has. The place as it is
        // here goes into a file like any other.
        let hidden = action == SAVE_AS && !qt::enabled(action);
        return match hidden && qt::enabled("downloadPlaceCopyAction") {
            true => qt::trigger_hidden(action),
            false => qt::trigger(action),
        };
    }
    if let Some(s) = SAVING.lock().unwrap().as_ref() {
        save_later(s);
    }
    Ok(())
}

fn save_later(s: &Saving) {
    let (started, action) = (s.started, s.action);
    retry_write(move || {
        // A recovery can outlast wait_written and even the next Save As.
        let current = SAVING
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.started == started && s.done.is_none());
        if current && trigger_save(action).is_err() {
            save_ends(false);
        }
    });
}

/// Start the waiter before asking Studio to write. A machine short of memory can
/// refuse a new thread, and the main thread cannot wait for the save itself.
fn save_thread<F: FnOnce() + Send + 'static>() -> std::io::Result<std::sync::mpsc::SyncSender<F>> {
    let (send, receive) = std::sync::mpsc::sync_channel::<F>(1);
    std::thread::Builder::new().spawn(move || {
        if let Ok(work) = receive.recv() {
            work();
        }
    })?;
    Ok(send)
}

pub(crate) fn retry_write(work: impl FnOnce() + Send + 'static) {
    let Ok(delay) = save_thread() else {
        // Still give Studio a turn, even if we cannot time the delay.
        let _ = qt::on_main(work);
        return;
    };
    let _ = delay.send(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = qt::on_main(work);
    });
}

fn follow_save(request: u64, save_as: bool, trigger: bool) {
    let started = Instant::now();
    let path = luau::document_path().filter(|_| !save_as);
    let action = if save_as { SAVE_AS } else { "fileSaveAction" };
    let waiter = {
        let mut saving = SAVING.lock().unwrap();
        if let Some(s) = saving.as_mut() {
            return s.again.push((request, save_as));
        }
        let to = path.as_deref().map_or(Destination::Unknown, destination);
        if matches!(to, Destination::Changed) {
            drop(saving);
            let _ = refuse(request, CHANGED);
            return;
        }
        let waiter = match save_thread() {
            Ok(thread) => thread,
            Err(error) => {
                drop(saving);
                let _ = refuse(request, &error.to_string());
                return;
            }
        };
        crate::message_box::save_begins();
        *saving = Some(Saving {
            started,
            action,
            to,
            done: path.as_deref().is_some_and(readonly).then_some(false),
            path,
            asking: false,
            error: None,
            again: Vec::new(),
        });
        waiter
    };
    crate::frame::begin();
    luau::saving();
    let triggered = if trigger {
        trigger_save(action)
    } else {
        Ok(())
    };
    let _ = waiter.send(move || {
        let done = triggered.and_then(|()| wait_written());
        line(format_args!(
            "save: {done:?} after {:.1} ms",
            started.elapsed().as_secs_f64() * 1e3
        ));
        let written = done.as_deref().ok().filter(|p| !p.is_empty());
        // A non-ASCII name can keep Studio from removing the old copy.
        // It still belongs to the previous save.
        if written.is_some() && crate::headless::no_shell() {
            crate::fs::COPY.lock().unwrap().clear();
        }
        let again = SAVING.lock().unwrap().take().unwrap().again;
        luau::saved(written);
        crate::frame::end();
        let answer = |request| {
            luau::reply(
                request,
                match &done {
                    Ok(path) => Message::DocumentSaved { path },
                    Err(e) => Message::BackendFault {
                        code: code::REQUEST,
                        detail: e,
                    },
                },
            )
        };
        answer(request);
        for (request, save_as) in again {
            // What changed since goes into a save of its own.
            if save_as || luau::dirty() {
                let _ = qt::on_main(move || save(request, save_as));
            } else {
                answer(request);
            }
        }
    });
}

/// Wait until the engine has written the place: its path, or nothing when it did not.
fn wait_written() -> Result<String, String> {
    let second = std::time::Duration::from_secs(1);
    // A wait may end sooner than asked for, also many times in a row.
    let mut since = std::time::Instant::now();
    let mut saving = SAVING.lock().unwrap();
    let refused = loop {
        let s = saving.as_ref().unwrap();
        if s.done.is_some() {
            break false;
        }
        // A Save As started during Stop may still be waiting for the driver
        // to choose a file. Only a write with a destination can finish now.
        if left() && s.path.is_none() && recovery().is_none() {
            break false;
        }
        if s.error.is_some_and(|at| at.elapsed() >= second) {
            break true;
        }
        if s.asking && !crate::headless::no_shell() {
            since = std::time::Instant::now();
        }
        if since.elapsed() > 120 * second {
            return Err("Studio did not write the place to its file.".to_owned());
        }
        saving = SAVED.wait_timeout(saving, second).unwrap().0;
    };
    let s = saving.as_ref().unwrap();
    if matches!(s.to, Destination::Changed) {
        return Err(CHANGED.to_owned());
    }
    let (written, to, path) = (s.done == Some(true), s.to, s.path.clone());
    drop(saving);
    let path = path.unwrap_or_default();
    if written {
        remember_file(&path);
    }
    if written || path.is_empty() {
        return Ok(path);
    }
    crate::message_box::save_blocked(obstacle(&path));
    if let Destination::Created(id) = to
        && on_disk(&path).is_some_and(|v| v.id == id)
    {
        // Cut off where the disk was full.
        let _ = std::fs::remove_file(path);
    }
    if refused {
        crate::message_box::save_refused();
    }
    Ok(String::new())
}

/// Remove the per-process empty `%TEMP%\Roblox\ContentProvider_<pid>` directory on shutdown.
pub fn cleanup_temp_dir() {
    crate::fs::remove_registry();
    if let Some(temp) = std::env::var_os("TEMP").or_else(|| std::env::var_os("TMP")) {
        let dir = std::path::PathBuf::from(temp)
            .join("Roblox")
            .join(format!("ContentProvider_{}", std::process::id()));
        let _ = std::fs::remove_dir(dir);
    }
}

/// Exit through the engine's own action, which closes the place session and releases its
/// lock file. Main thread.
pub fn exit_engine() {
    retry_locks();
    crate::studio_settings::exit();
    crate::frame::exit_sdl();
    crate::pools::leave_settings();
    if let Err(e) = qt::trigger("fileExitAction") {
        // Closed while Studio starts: its window isn't made yet, and no place is open.
        end(&e);
    }
}

/// Let go of the lock files, such as the place's `.lock`, and end at once.
fn end(why: &str) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    cleanup_temp_dir();
    let released = qt::release_locks().unwrap_or_else(|e| trace::fault(code::QT, &e));
    line(format_args!(
        "shutdown: {why}, {released} lock file(s) released"
    ));
    // SAFETY: ends this process; the unsaved document is intentionally dropped.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    unreachable!()
}

/// The document survived the engine's close: Studio is waiting on its save prompt. End the
/// session without saving. The place file is never written. Runs in the document's step.
pub fn abandon(steps: u32) {
    // Let Studio finish an in-flight file sync. Killing it between the two writes
    // of its safety bit makes the next open report a crash.
    static SYNC_WAIT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    if steps > 0
        || studio_setting("File_Sync_Persistence_SafetyBit") == "true"
            && SYNC_WAIT.get_or_init(Instant::now).elapsed() < std::time::Duration::from_secs(2)
    {
        // A document that Studio closes without a question is gone within a few steps, however long each
        // takes on a busy computer.
        if !crate::beat::closing() {
            let _ = qt::on_main(move || luau::submit(0, Job::Abandon(steps.saturating_sub(1))));
        }
        return;
    }
    end("unsaved changes discarded");
}
