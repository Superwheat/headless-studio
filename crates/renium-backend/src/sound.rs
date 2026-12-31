//! Sound without a sound card, and in recordings.
//!
//! An engine without a window finds one device, ours. It takes the samples in the time they would
//! play, and nobody hears them: so games sound the same on every machine, and the person's own
//! device is left alone. What any device is given goes to a recording, too, when one is made.
pub(crate) mod files;
pub(crate) mod samples;
pub(crate) mod vorbis;

use crate::d3d::{Guid, HRESULT, Raw, S_OK};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use windows_sys::Win32::System::Com::CoTaskMemAlloc;

const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const BUFFER_TOO_LARGE: HRESULT = 0x8889_0006_u32 as i32;

/// The methods of one of our objects.
struct Table<const N: usize>([*const (); N]);
// SAFETY: functions.
unsafe impl<const N: usize> Sync for Table<N> {}

/// Each interface is known by the first part of its number; `IUnknown`'s is zero.
const DEVICE: u32 = 0xd666_063f;
const COLLECTION: u32 = 0x0bd7_a1be;
const STORE: u32 = 0x886d_8eeb;
const CLIENT: u32 = 0x1cb9_ad4c;
const RENDER: u32 = 0xf294_acfc;

unsafe extern "system" fn query<const IID: u32>(
    this: Raw,
    iid: *const Guid,
    out: *mut Raw,
) -> HRESULT {
    unsafe {
        let same = [0, IID].contains(&(*iid).0);
        *out = if same { this } else { std::ptr::null_mut() };
        if !same {
            return E_NOINTERFACE;
        }
        let add: extern "system" fn(Raw) -> u32 = std::mem::transmute(crate::d3d::slot(this, 1));
        add(this);
    }
    S_OK
}

/// Of the objects that stay as long as the engine.
extern "system" fn stays(_: Raw) -> u32 {
    1
}

/// Such an object, which is only its methods.
fn fixed<const N: usize>(at: &OnceLock<usize>, table: &'static Table<N>) -> Raw {
    *at.get_or_init(|| Box::into_raw(Box::new(table)) as usize) as Raw
}

unsafe fn copied<T: Copy>(data: &[T]) -> *mut T {
    unsafe {
        let to = CoTaskMemAlloc(size_of_val(data)).cast::<T>();
        to.copy_from_nonoverlapping(data.as_ptr(), data.len());
        to
    }
}

pub fn device() -> Raw {
    static TABLE: Table<7> = Table([
        query::<DEVICE> as *const (),
        stays as *const (),
        stays as *const (),
        activate as *const (),
        store as *const (),
        id as *const (),
        state as *const (),
    ]);
    static AT: OnceLock<usize> = OnceLock::new();
    fixed(&AT, &TABLE)
}

pub fn devices() -> Raw {
    static TABLE: Table<5> = Table([
        query::<COLLECTION> as *const (),
        stays as *const (),
        stays as *const (),
        one as *const (),
        item as *const (),
    ]);
    static AT: OnceLock<usize> = OnceLock::new();
    fixed(&AT, &TABLE)
}

unsafe extern "system" fn one(_: Raw, out: *mut u32) -> HRESULT {
    unsafe { *out = 1 };
    S_OK
}

unsafe extern "system" fn item(_: Raw, _: u32, out: *mut Raw) -> HRESULT {
    unsafe { *out = device() };
    S_OK
}

const NAME: &str = "{0.0.0.00000000}.{00000000-0000-0000-0000-72656e69756d}";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Whether `name` is our device's.
pub unsafe fn is_ours(name: *const u16) -> bool {
    let ours = wide(NAME);
    unsafe { (0..ours.len()).all(|i| *name.add(i) == ours[i]) }
}

unsafe extern "system" fn id(_: Raw, out: *mut *mut u16) -> HRESULT {
    unsafe { *out = copied(&wide(NAME)) };
    S_OK
}

unsafe extern "system" fn state(_: Raw, out: *mut u32) -> HRESULT {
    unsafe { one(std::ptr::null_mut(), out) }
}

unsafe extern "system" fn store(_: Raw, _: u32, out: *mut Raw) -> HRESULT {
    static TABLE: Table<8> = Table([
        query::<STORE> as *const (),
        stays as *const (),
        stays as *const (),
        one as *const (),
        key as *const (),
        value as *const (),
        stays as *const (),
        stays as *const (),
    ]);
    static AT: OnceLock<usize> = OnceLock::new();
    unsafe { *out = fixed(&AT, &TABLE) };
    S_OK
}

/// The names of a device.
const NAMES: Guid = Guid(
    0xa45c254e,
    0xdf1c,
    0x4efd,
    [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
);

unsafe extern "system" fn key(_: Raw, _: u32, out: *mut (Guid, u32)) -> HRESULT {
    unsafe { *out = (NAMES, 14) };
    S_OK
}

unsafe extern "system" fn value(_: Raw, key: *const (Guid, u32), out: *mut [usize; 3]) -> HRESULT {
    const VT_LPWSTR: usize = 31;
    unsafe {
        *out = [0; 3];
        if (*key).0 == NAMES {
            *out = [VT_LPWSTR, copied(&wide("No speaker")) as usize, 0];
        }
    }
    S_OK
}

unsafe extern "system" fn activate(
    _: Raw,
    iid: *const Guid,
    _: u32,
    _: Raw,
    out: *mut Raw,
) -> HRESULT {
    static TABLE: Table<15> = Table([
        query::<CLIENT> as *const (),
        add::<Client> as *const (),
        end::<Client> as *const (),
        initialize as *const (),
        size as *const (),
        latency as *const (),
        padding as *const (),
        supported as *const (),
        mix_format as *const (),
        period as *const (),
        start as *const (),
        stop as *const (),
        reset as *const (),
        set_event as *const (),
        service as *const (),
    ]);
    unsafe {
        *out = std::ptr::null_mut();
        if (*iid).0 != CLIENT {
            return E_NOINTERFACE;
        }
        *out = new(&TABLE.0, Client::default());
    }
    S_OK
}

/// An object that is counted.
#[repr(C)]
struct Counted<T> {
    table: *const *const (),
    count: AtomicU32,
    is: T,
}

fn new<T>(table: &'static [*const ()], is: T) -> Raw {
    let object = Counted {
        table: table.as_ptr(),
        count: AtomicU32::new(1),
        is,
    };
    Box::into_raw(Box::new(object)).cast()
}

unsafe fn of<'a, T>(this: Raw) -> &'a T {
    unsafe { &(*this.cast::<Counted<T>>()).is }
}

unsafe extern "system" fn add<T>(this: Raw) -> u32 {
    unsafe { (*this.cast::<Counted<T>>()).count.fetch_add(1, AcqRel) + 1 }
}

unsafe extern "system" fn end<T>(this: Raw) -> u32 {
    unsafe {
        let left = (*this.cast::<Counted<T>>()).count.fetch_sub(1, AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this.cast::<Counted<T>>()));
        }
        left
    }
}

type Client = Mutex<Playing>;

#[derive(Default)]
struct Playing {
    rate: u32,
    buffer: Vec<u8>,
    /// In frames, one sample for each channel.
    size: u32,
    queued: f64,
    /// Until when what has played is taken off `queued`; none while it is stopped.
    at: Option<Instant>,
    event: usize,
}

impl Playing {
    fn padding(&mut self) -> u32 {
        if let Some(at) = &mut self.at {
            let now = Instant::now();
            let played = (now - *at).as_secs_f64() * f64::from(self.rate);
            self.queued = (self.queued - played).max(0.);
            *at = now;
        }
        self.queued.ceil() as u32
    }
}

unsafe fn playing<'a>(client: Raw) -> std::sync::MutexGuard<'a, Playing> {
    unsafe { of::<Client>(client) }.lock().unwrap()
}

/// WAVEFORMATEX, whose fields lie at uneven places: the rate at 4, the bytes of a frame at 12, how
/// many bytes follow at 16.
pub unsafe fn format_of(format: *const u8) -> Vec<u8> {
    unsafe {
        let more = format.add(16).cast::<u16>().read_unaligned();
        std::slice::from_raw_parts(format, 18 + usize::from(more)).to_vec()
    }
}

fn rate_of(format: &[u8]) -> u32 {
    u32::from_le_bytes(format[4..8].try_into().unwrap())
}

fn frame_of(format: &[u8]) -> usize {
    u16::from_le_bytes([format[12], format[13]]).into()
}

unsafe extern "system" fn initialize(
    this: Raw,
    _: u32,
    _: u32,
    length: i64,
    _: i64,
    format: *const u8,
    _: *const Guid,
) -> HRESULT {
    unsafe {
        let format = format_of(format);
        let mut p = playing(this);
        p.rate = rate_of(&format);
        // As much as asked for, but not less than three times what is taken at once.
        p.size = (length.max(600_000) as u64 * u64::from(p.rate) / 10_000_000) as u32;
        p.buffer = vec![0; p.size as usize * frame_of(&format)];
    }
    S_OK
}

unsafe extern "system" fn size(this: Raw, out: *mut u32) -> HRESULT {
    unsafe { *out = playing(this).size };
    S_OK
}

unsafe extern "system" fn latency(_: Raw, out: *mut i64) -> HRESULT {
    unsafe { *out = 0 };
    S_OK
}

unsafe extern "system" fn padding(this: Raw, out: *mut u32) -> HRESULT {
    unsafe { *out = playing(this).padding() };
    S_OK
}

unsafe extern "system" fn supported(
    _: Raw,
    _: u32,
    _: *const u8,
    closest: *mut *mut u8,
) -> HRESULT {
    if !closest.is_null() {
        unsafe { *closest = std::ptr::null_mut() };
    }
    S_OK
}

/// Two channels of 48,000 floats a second: what Windows gives with most devices.
unsafe extern "system" fn mix_format(_: Raw, out: *mut *mut u8) -> HRESULT {
    let mut format = [0; 40];
    let mut put = |at: usize, bytes: &[u8]| format[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &0xfffe_u16.to_le_bytes());
    put(2, &2_u16.to_le_bytes());
    put(4, &48_000_u32.to_le_bytes());
    put(8, &(48_000_u32 * 8).to_le_bytes());
    put(12, &8_u16.to_le_bytes());
    put(14, &32_u16.to_le_bytes());
    put(16, &22_u16.to_le_bytes());
    put(18, &32_u16.to_le_bytes());
    put(20, &3_u32.to_le_bytes());
    // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
    put(
        24,
        &[
            3, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71,
        ],
    );
    unsafe { *out = copied(&format) };
    S_OK
}

/// Of how often the engine is asked for samples. It mixes 21 ms at once.
const PERIOD: Duration = Duration::from_millis(20);

unsafe extern "system" fn period(_: Raw, usual: *mut i64, least: *mut i64) -> HRESULT {
    for out in [usual, least] {
        if !out.is_null() {
            unsafe { *out = PERIOD.as_nanos() as i64 / 100 };
        }
    }
    S_OK
}

unsafe extern "system" fn start(this: Raw) -> HRESULT {
    let mut p = unsafe { playing(this) };
    p.at = Some(Instant::now());
    EVENTS.lock().unwrap().push(p.event);
    S_OK
}

unsafe extern "system" fn stop(this: Raw) -> HRESULT {
    let mut p = unsafe { playing(this) };
    p.padding();
    p.at = None;
    EVENTS.lock().unwrap().retain(|&event| event != p.event);
    S_OK
}

unsafe extern "system" fn reset(this: Raw) -> HRESULT {
    unsafe { playing(this) }.queued = 0.;
    S_OK
}

unsafe extern "system" fn set_event(this: Raw, event: Raw) -> HRESULT {
    unsafe { playing(this) }.event = event as usize;
    S_OK
}

/// What a mixer of the engine waits for while it plays to us. Nobody signals it: `pause` ends the
/// wait in time, and the mixer then fills what has become free. A thread that signals would cost as
/// much as the mixer.
static EVENTS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// How long the engine may wait for `event`, which wanted `timeout`: a mixer wants 200 ms.
pub fn pause(event: Raw, timeout: u32) -> u32 {
    if timeout == 200 && EVENTS.lock().unwrap().contains(&(event as usize)) {
        PERIOD.as_millis() as u32
    } else {
        timeout
    }
}

unsafe extern "system" fn service(this: Raw, iid: *const Guid, out: *mut Raw) -> HRESULT {
    static TABLE: Table<5> = Table([
        query::<RENDER> as *const (),
        add::<Render> as *const (),
        end::<Render> as *const (),
        get_buffer as *const (),
        release_buffer as *const (),
    ]);
    unsafe {
        *out = std::ptr::null_mut();
        if (*iid).0 != RENDER {
            return E_NOINTERFACE;
        }
        add::<Client>(this);
        *out = new(&TABLE.0, Render(this));
    }
    S_OK
}

struct Render(Raw);

impl Drop for Render {
    fn drop(&mut self) {
        unsafe { end::<Client>(self.0) };
    }
}

unsafe extern "system" fn get_buffer(this: Raw, frames: u32, out: *mut *mut u8) -> HRESULT {
    let mut p = unsafe { playing(of::<Render>(this).0) };
    if frames + p.padding() > p.size {
        return BUFFER_TOO_LARGE;
    }
    unsafe { *out = p.buffer.as_mut_ptr() };
    S_OK
}

unsafe extern "system" fn release_buffer(this: Raw, frames: u32, _: u32) -> HRESULT {
    unsafe { playing(of::<Render>(this).0) }.queued += f64::from(frames);
    S_OK
}

// ---------------------------------------------------------------------------------------
// Recordings.

pub struct Tape {
    path: PathBuf,
    failed: Arc<OnceLock<String>>,
    begun: (Instant, SystemTime),
    /// The first device that is given something, and its format.
    from: Option<(usize, Vec<u8>)>,
    file: std::io::BufWriter<tempfile::NamedTempFile>,
    /// Without the header.
    bytes: u64,
}

/// By the numbers of their captures.
static TAPES: Mutex<Vec<(u64, Tape)>> = Mutex::new(Vec::new());
static TAPING: AtomicBool = AtomicBool::new(false);

pub fn taping() -> bool {
    TAPING.load(Relaxed)
}

/// Write what is played from now on into the wave file `path`, for `capture`.
pub fn begin(capture: u64, path: &Path, failed: Arc<OnceLock<String>>) -> Result<(), String> {
    let file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(path))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let tape = Tape {
        path: path.into(),
        failed,
        begun: (Instant::now(), SystemTime::now()),
        from: None,
        file: std::io::BufWriter::with_capacity(1 << 20, file),
        bytes: 0,
    };
    TAPES.lock().unwrap().push((capture, tape));
    TAPING.store(true, Relaxed);
    Ok(())
}

impl Tape {
    /// How many bytes play in `time`.
    fn until(&mut self, time: Duration) -> u64 {
        let format = &self.from.as_ref().unwrap().1;
        let frames = (time.as_secs_f64() * f64::from(rate_of(format))) as u64;
        frames * frame_of(format) as u64
    }

    fn silence(&mut self, bytes: u64) -> std::io::Result<()> {
        self.bytes += bytes;
        std::io::copy(
            &mut std::io::Read::take(std::io::repeat(0), bytes),
            &mut self.file,
        )?;
        Ok(())
    }

    /// `data` is played by `device`, or as much silence.
    fn hear(
        &mut self,
        device: usize,
        format: &[u8],
        data: Option<&[u8]>,
        len: usize,
    ) -> std::io::Result<()> {
        let first = self.from.is_none();
        if first {
            self.from = Some((device, format.to_vec()));
            // Its lengths come at the end.
            self.file.write_all(&header(format, 0))?;
        }
        if self.from.as_ref().unwrap().0 != device {
            return Ok(());
        }
        // The engine stops its sound where nothing happens. What is a little late is only that.
        let now = self.until(self.begun.0.elapsed());
        let late = self.until(Duration::from_millis(if first { 0 } else { 60 }));
        if now > self.bytes + late {
            self.silence(now - self.bytes)?;
        }
        match data {
            Some(data) => {
                self.bytes += data.len() as u64;
                self.file.write_all(data)
            }
            None => self.silence(len as u64),
        }
    }

    /// False when nothing played on this machine.
    pub fn finish(self, length: Duration) -> Result<bool, String> {
        let path = self.path.clone();
        self.save(length)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn save(mut self, length: Duration) -> std::io::Result<bool> {
        let Some((_, format)) = self.from.clone() else {
            return Ok(false);
        };
        let bytes = self.until(length);
        self.silence(bytes.saturating_sub(self.bytes))?;
        let mut file = self.file.into_inner()?;
        let header = header(&format, bytes as u32);
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header)?;
        file.as_file().set_len(header.len() as u64 + bytes)?;
        file.as_file().set_modified(self.begun.1)?;
        file.into_temp_path().persist(&self.path)?;
        Ok(true)
    }
}

fn header(format: &[u8], bytes: u32) -> Vec<u8> {
    let of = format.len() as u32;
    let mut h = b"RIFF".to_vec();
    h.extend((20 + of + bytes).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(of.to_le_bytes());
    h.extend(format);
    h.extend(b"data");
    h.extend(bytes.to_le_bytes());
    h
}

/// `device` plays `frames` of `format` from `data`. On the engine's sound thread.
pub unsafe fn heard(device: usize, format: &[u8], data: *const u8, frames: u32, silent: bool) {
    let len = frames as usize * frame_of(format);
    let data = (!silent).then(|| unsafe { std::slice::from_raw_parts(data, len) });
    TAPES.lock().unwrap().retain_mut(|(_, t)| {
        let heard = t.hear(device, format, data, len);
        if let Err(e) = &heard {
            let _ = t.failed.set(format!("{}: {e}", t.path.display()));
        }
        heard.is_ok()
    });
}

/// Stop taking samples. Dropping the tape discards its temporary file.
pub fn take(capture: u64) -> Option<Tape> {
    let mut tapes = TAPES.lock().unwrap();
    let tape = tapes.extract_if(.., |(of, _)| *of == capture).next();
    TAPING.store(!tapes.is_empty(), Relaxed);
    tape.map(|(_, tape)| tape)
}
