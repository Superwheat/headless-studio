//! Requests from programs that come and go, over a port of this computer: `--listen FILE`, and what
//! Renium Studio's window offers each program of its user (docs/HEADLESS.md).
use serde::Serialize;
use serde_json::{Value, json, value::RawValue};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Result, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// Sends the line of an answer.
pub type Answer = Box<dyn Fn(&str) -> Result<()> + Send>;
pub type Form = Box<dyn Fn(&str) -> Result<mpsc::Receiver<bool>> + Send>;

pub struct Request {
    pub value: Value,
    /// Which connection it came by.
    pub from: u64,
    pub answer: Answer,
    pub form: Option<Form>,
}

struct Pending {
    call: Value,
    id: String,
    answer: mpsc::Sender<bool>,
}

/// One reader per connection. Only this reader can answer its outstanding
/// elicitation, even when other clients send requests with the same IDs.
#[derive(Default)]
pub struct Forms(Option<Arc<Mutex<Option<Pending>>>>);

impl Forms {
    pub fn receive(
        &mut self,
        request: &mut Request,
        send: impl Fn(&str) -> Result<()> + Send + 'static,
    ) -> bool {
        let value = &request.value;
        if value["method"] == "initialize" {
            let capability = &value["params"]["capabilities"]["elicitation"];
            self.0 = capability
                .as_object()
                .filter(|o| o.is_empty() || capability["form"].is_object())
                .map(|_| Arc::default());
        }
        let Some(forms) = &self.0 else { return true };
        if value.get("method").is_none() && value["id"].is_string() {
            let mut active = forms.lock().unwrap();
            if let Some(p) = active.take_if(|p| value["id"] == p.id) {
                let accepted =
                    value.get("error").is_none() && value["result"]["action"] == "accept";
                let _ = p.answer.send(accepted);
            }
            return false;
        }
        if value["method"] == "notifications/cancelled" {
            forms
                .lock()
                .unwrap()
                .take_if(|p| p.call == value["params"]["requestId"]);
        }
        if request.is("get_permissions") || request.is("request_permission_change") {
            let slot = Arc::downgrade(forms);
            let call = value["id"].clone();
            request.form = Some(Box::new(move |message| {
                let id = token()?;
                let (answer, replies) = mpsc::channel();
                let form = json!({"jsonrpc":"2.0","id":id,"method":"elicitation/create",
                    "params":{"mode":"form","message":message,"requestedSchema":{"type":"object","properties":{}}}});
                let state = slot.upgrade().ok_or(std::io::ErrorKind::BrokenPipe)?;
                *state.lock().unwrap() = Some(Pending {
                    id,
                    call: call.clone(),
                    answer,
                });
                send(&format!("{form}\n"))?;
                Ok(replies)
            }));
        }
        true
    }
}

#[test]
fn only_the_client_shown_the_form_can_approve() {
    let request = |line: &[u8]| Request::new(line, 0, Box::new(|_| Ok(())));
    let client = || {
        let mut forms = Forms::default();
        let mut init =
            request(br#"{"method":"initialize","params":{"capabilities":{"elicitation":{}}}}"#);
        forms.receive(&mut init, |_| Ok(()));
        forms
    };
    let (mut owner, mut other) = (client(), client());
    let mut call =
        request(br#"{"id":1,"method":"tools/call","params":{"name":"request_permission_change"}}"#);
    let (tx, rx) = mpsc::channel::<Value>();
    owner.receive(&mut call, move |line| {
        tx.send(serde_json::from_str(line)?).unwrap();
        Ok(())
    });
    let answer = call.form.unwrap()("Allow?").unwrap();
    let prompt = rx.recv().unwrap();
    assert_eq!(prompt["params"]["mode"], "form");
    let reply = json!({"id":prompt["id"],"result":{"action":"accept"}});
    let mut accept = request(reply.to_string().as_bytes());
    assert!(!other.receive(&mut accept, |_| Ok(())));
    assert!(matches!(answer.try_recv(), Err(mpsc::TryRecvError::Empty)));
    assert!(!owner.receive(&mut accept, |_| Ok(())));
    assert!(answer.recv().unwrap());
}

/// The code of a failure and what to say.
pub type Failure = (i32, String);

/// A result. What Luau returned stays the text it came as, because a large table takes gigabytes
/// once it is parsed.
#[derive(Serialize)]
pub struct Told {
    #[serde(flatten)]
    pub about: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Box<RawValue>>,
}

impl From<Value> for Told {
    fn from(about: Value) -> Self {
        Self {
            about,
            values: None,
        }
    }
}

/// The line that answers the request `id`.
pub fn reply(id: &Value, result: std::result::Result<impl Serialize, Failure>) -> String {
    let (key, told) = match result {
        Ok(v) => ("result", serde_json::to_string(&v)),
        Err((code, e)) => (
            "error",
            Ok(json!({ "code": code, "message": e }).to_string()),
        ),
    };
    let told = told.expect("every key is a text");
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"{key}\":{told}}}\n")
}

#[test]
fn replies() {
    let values = RawValue::from_string("[[1e2,{\"a\":null}]]".into()).unwrap();
    let told = Told {
        about: json!({ "ms": 5 }),
        values: Some(values),
    };
    let line = r#"{"jsonrpc":"2.0","id":"x","result":{"ms":5,"values":[[1e2,{"a":null}]]}}"#;
    assert_eq!(reply(&json!("x"), Ok(told)), line.to_owned() + "\n");
    let line = r#"{"jsonrpc":"2.0","id":7,"result":{}}"#;
    let nothing = Told::from(json!({}));
    assert_eq!(reply(&json!(7), Ok(nothing)), line.to_owned() + "\n");
}

/// The line with U+FFFD for each half of a character. A program that cuts a text in the middle of one
/// sends such a half, and no text here can hold it.
fn whole(line: &[u8]) -> Vec<u8> {
    let half = |at: usize| {
        let code = line.get(at..at + 6)?.strip_prefix(b"\\u")?;
        u32::from_str_radix(str::from_utf8(code).ok()?, 16).ok()
    };
    let (mut told, mut at) = (Vec::with_capacity(line.len()), 0);
    while at < line.len() {
        let (len, lone) = match (half(at), half(at + 6)) {
            (Some(0xd800..0xdc00), Some(0xdc00..0xe000)) => (12, false),
            (Some(0xd800..0xe000), _) => (6, true),
            _ if line[at] == b'\\' => (2, false),
            _ => (1, false),
        };
        let end = line.len().min(at + len);
        told.extend_from_slice(if lone { b"\\ufffd" } else { &line[at..end] });
        at = end;
    }
    told
}

#[test]
fn utf8_and_escaped_characters() {
    let ask = |line: &str| Request::new(line.as_bytes(), 0, Box::new(|_| Ok(()))).value;
    assert_eq!(ask("\u{feff}{\"id\":1}")["id"], 1);
    let line =
        r#"{"id":"\ud83d\ude42","a":"\ud83d","b":"\ude42\ud83dx","c":"\\ud83d","d":"\u00e9"}"#;
    let whole =
        json!({ "id": "🙂", "a": "\u{fffd}", "b": "\u{fffd}\u{fffd}x", "c": "\\ud83d", "d": "é" });
    assert_eq!(ask(line), whole);
    assert_eq!(ask(r#"{"id":1,"a":"\ud83d"#)["id"], Value::Null);
}

impl Request {
    pub fn new(line: &[u8], from: u64, answer: Answer) -> Self {
        // Windows PowerShell can start the pipe with a UTF-8 byte order mark.
        let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        let value = match line.trim_ascii() {
            [] => json!({}),
            line => serde_json::from_slice(line)
                .or_else(|e| serde_json::from_slice(&whole(line)).map_err(|_| e))
                .unwrap_or_else(|e| json!({ "id": null, "error": e.to_string() })),
        };
        Self {
            value,
            from,
            answer,
            form: None,
        }
    }

    pub fn is(&self, name: &str) -> bool {
        tool(&self.value).0 == name
    }
}

pub fn tool(request: &Value) -> (&str, &Value) {
    let params = &request["params"];
    match request["method"].as_str().unwrap_or_default() {
        "tools/call" => (
            params["name"].as_str().unwrap_or_default(),
            &params["arguments"],
        ),
        name => (name, params),
    }
}

/// The connections whose `stop` or `close` waits for its turn, since when, and whether it is `close`.
pub static STOPS: Mutex<Vec<(u64, Instant, bool)>> = Mutex::new(Vec::new());

/// Give an ordinary command a second to finish before another connection interrupts it.
pub const STOP_GRACE: Duration = Duration::from_secs(1);

/// What is at work and what waits for it.
#[derive(Default)]
pub struct Queue {
    /// The connection that asked for the `run`, `wait` or `input` at work, and since when it is.
    pub at_work: Option<(u64, Instant)>,
    /// The connections of the requests that wait for their turn.
    pub waiting: Vec<u64>,
    /// The connections that nobody reads any more, though they have answers to come.
    gone: Vec<u64>,
    /// How long the program stays when nobody is connected.
    pub idle: Duration,
}

pub static QUEUE: LazyLock<Mutex<Queue>> = LazyLock::new(Default::default);

/// Whether nobody needs what `from` asked for: that program is gone, and another one waits or nobody
/// came for a long time. What it wants done has begun by then.
pub fn abandoned(from: u64) -> bool {
    let queue = QUEUE.lock().unwrap();
    queue.gone.contains(&from)
        && matches!(queue.at_work, Some((who, at)) if who == from && at.elapsed() >= STOP_GRACE)
        && (queue.waiting.iter().any(|w| *w != from) || idle(Duration::ZERO, queue.idle))
}

#[test]
fn a_program_that_is_gone_holds_up_no_other() {
    let begun = Instant::now().checked_sub(STOP_GRACE).unwrap();
    let set = |at_work, waiting: &[u64], gone: &[u64]| {
        *QUEUE.lock().unwrap() = Queue {
            at_work,
            waiting: waiting.into(),
            gone: gone.into(),
            idle: Duration::MAX,
        };
    };
    set(Some((801, begun)), &[801, 802], &[801]);
    assert!(abandoned(801) && !abandoned(802));
    // Somebody still reads, only its own requests wait, it has just begun, or it is a `play`.
    set(Some((801, begun)), &[802], &[]);
    assert!(!abandoned(801));
    set(Some((801, begun)), &[801], &[801]);
    assert!(!abandoned(801));
    set(Some((801, Instant::now())), &[802], &[801]);
    assert!(!abandoned(801));
    set(None, &[802], &[801]);
    assert!(!abandoned(801));
}

/// How long a reader has for a reply. On a busy computer it can be late and as healthy as any.
pub const REPLY_WAIT: Duration = Duration::from_secs(60);

/// `rbx` leaves a connection that brings nothing for a minute, however long its request takes.
const ALIVE: Duration = Duration::from_secs(30);

/// What of its replies a reader may leave unread, beside one of any size. More only comes for a program
/// that asks on and on without reading.
const MOST_UNREAD: usize = 64 << 20;

/// How many replies nobody has read yet.
static UNREAD: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// The bytes that wait for one reader; none once it left too many.
type Waits = Arc<Mutex<Option<usize>>>;

struct Unread(String, Waits);

impl Drop for Unread {
    fn drop(&mut self) {
        if let Some(waits) = &mut *self.1.lock().unwrap() {
            *waits -= self.0.len();
        }
        *UNREAD.0.lock().unwrap() -= 1;
        UNREAD.1.notify_all();
    }
}

/// Sends one reader its lines with `write`, in order and from a thread of its own: whoever answers has
/// others to serve and waits for no reader. While it is `owed` answers it gets a space now and then,
/// which JSON allows before the next one. Nothing follows a line that could not be written or that is
/// one too many. Then `write` is dropped.
pub fn in_order(
    mut write: impl FnMut(&[u8]) -> Result<()> + Send + 'static,
    owed: Arc<AtomicUsize>,
) -> impl Fn(&str) -> Result<()> + Clone + Send + 'static {
    let (to, lines) = mpsc::channel::<Unread>();
    std::thread::spawn(move || {
        loop {
            let written = match lines.recv_timeout(ALIVE) {
                Ok(line) if line.1.lock().unwrap().is_none() => break,
                Ok(line) => write(line.0.as_bytes()),
                Err(RecvTimeoutError::Timeout) if owed.load(Relaxed) > 0 => write(b" "),
                Err(RecvTimeoutError::Timeout) => Ok(()),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if written.is_err() {
                break;
            }
        }
    });
    let waits = Waits::new(Mutex::new(Some(0)));
    move |line| {
        let mut own = waits.lock().unwrap();
        let before = own.ok_or(std::io::ErrorKind::BrokenPipe)?;
        *own = (before == 0 || before + line.len() <= MOST_UNREAD).then_some(before + line.len());
        // Of one too many the thread only has to hear.
        let (fits, line) = (own.is_some(), own.map_or("", |_| line));
        drop(own);
        *UNREAD.0.lock().unwrap() += 1;
        let sent = to.send(Unread(line.to_owned(), waits.clone()));
        (sent.is_ok() && fits)
            .then_some(())
            .ok_or_else(|| std::io::ErrorKind::BrokenPipe.into())
    }
}

/// Before this program ends, let the readers have what is theirs. Whether they have it all.
pub fn flush(limit: Duration) -> bool {
    let unread = UNREAD.0.lock().unwrap();
    let waited = UNREAD.1.wait_timeout_while(unread, limit, |n| *n > 0);
    // On Windows, exiting with the socket open can reset it and discard even
    // replies already written. End the stream while the program is still here.
    for socket in STREAMS.lock().unwrap().iter().filter_map(Weak::upgrade) {
        let _ = socket.shutdown(Shutdown::Both);
    }
    !waited.unwrap().1.timed_out()
}

/// `flush` ends the connections of every test.
#[cfg(test)]
static FLUSHES: Mutex<()> = Mutex::new(());

#[test]
fn whoever_finished_sending_gets_the_end() {
    let _alone = FLUSHES.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("port");
    let (take, taken) = mpsc::channel();
    start(&file, move |request| take.send(request).unwrap()).unwrap();
    let about: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let port = about["port"].as_u64().unwrap() as u16;
    let mut to = TcpStream::connect(("127.0.0.1", port)).unwrap();
    to.set_read_timeout(Some(REPLY_WAIT / 4)).unwrap();
    let asked = format!(
        "{}\n{{\"id\":1}}\n{{\"id\":2}}\n",
        about["token"].as_str().unwrap()
    );
    to.write_all(asked.as_bytes()).unwrap();
    to.shutdown(Shutdown::Write).unwrap();
    let (first, _second) = (taken.recv().unwrap(), taken.recv().unwrap());
    let own = to.local_addr().unwrap();
    let reads = |s: &Arc<TcpStream>| s.peer_addr().is_ok_and(|a| a == own);
    while CONNECTIONS.lock().unwrap().0.iter().any(reads) {
        std::thread::yield_now();
    }
    (first.answer)("one").unwrap();
    assert!(flush(REPLY_WAIT));
    let mut got = String::new();
    to.read_to_string(&mut got).unwrap();
    assert_eq!(got.trim(), "one");
}

#[test]
fn a_late_reader_holds_up_nobody() {
    let _alone = FLUSHES.lock().unwrap();
    let (read, reads) = mpsc::channel();
    let (to, got) = mpsc::channel();
    let write = move |line: &[u8]| {
        (reads.recv()).map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        to.send(line.to_vec()).unwrap();
        Ok(())
    };
    let answer = in_order(write, Arc::default());
    for line in ["one", "two"] {
        answer(line).unwrap();
    }
    assert!(got.try_recv().is_err());
    for line in ["one", "two"] {
        read.send(()).unwrap();
        assert_eq!(got.recv().unwrap(), line.as_bytes());
    }
    drop(read);
    answer("three").unwrap();
    assert!(flush(REPLY_WAIT));
    while answer("four").is_ok() {
        std::thread::yield_now();
    }
}

#[test]
fn a_program_that_only_asks_is_left() {
    let (read, reads) = mpsc::channel::<()>();
    let (to, got) = mpsc::channel();
    let write = move |line: &[u8]| {
        to.send(line.len()).unwrap();
        reads
            .recv()
            .map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    };
    let answer = in_order(write, Arc::default());
    let large = " ".repeat(MOST_UNREAD + 1);
    answer(&large).unwrap();
    assert_eq!(got.recv().unwrap(), large.len());
    assert!(answer(" ").is_err() && answer(" ").is_err());
    read.send(()).unwrap();
    assert!(got.recv().is_err());
}

/// A socket timeout applies to one write. Small reads at the other end
/// must not buy another full wait for every part of a large reply.
pub fn write_reply(mut to: &TcpStream, mut data: &[u8], end: Instant) -> Result<()> {
    while !data.is_empty() {
        let left = end
            .checked_duration_since(Instant::now())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        to.set_write_timeout(Some(left))?;
        match to.write(data) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => data = &data[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => (),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Whether another connection's `stop`, or its `close`, has waited for `grace`.
pub fn stopped_for(from: u64, grace: Duration, close: bool) -> bool {
    let waiting = |&(who, at, closes): &(u64, Instant, bool)| {
        who != from && closes == close && at.elapsed() >= grace
    };
    STOPS.lock().unwrap().iter().any(waiting)
}

#[cfg(windows)]
pub use renium_ipc::patience::awake;

#[cfg(not(windows))]
pub fn awake() -> Duration {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed()
}

/// Short connections, including ones asking only for status, can come and go between requests.
static CONNECTIONS: Mutex<(Vec<Arc<TcpStream>>, Duration)> =
    Mutex::new((Vec::new(), Duration::ZERO));

/// All that are open, also those that finished sending and wait for their replies.
static STREAMS: Mutex<Vec<Weak<TcpStream>>> = Mutex::new(Vec::new());

pub fn idle(used: Duration, limit: Duration) -> bool {
    let (connected, left) = &*CONNECTIONS.lock().unwrap();
    connected.is_empty() && awake().saturating_sub(used.max(*left)) > limit
}

pub fn token() -> Result<String> {
    let mut random = [0u8; 16];
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::*;
        // SAFETY: a buffer of the length it is given.
        let status = unsafe {
            let flags = BCRYPT_USE_SYSTEM_PREFERRED_RNG;
            BCryptGenRandom(std::ptr::null_mut(), random.as_mut_ptr(), 16, flags)
        };
        if status < 0 {
            return Err(std::io::Error::other(format!(
                "no random token ({status:#x})"
            )));
        }
    }
    #[cfg(target_os = "macos")]
    std::io::Read::read_exact(&mut File::open("/dev/urandom")?, &mut random)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(random)))
}

/// Once nothing is written to it any more, a connection is over for the other side too: a partial line
/// cannot be followed by another answer.
struct Ends(Arc<TcpStream>, u64, Arc<AtomicUsize>);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
        if self.2.load(Relaxed) > 0 {
            QUEUE.lock().unwrap().gone.push(self.1);
        }
    }
}

/// Take connections on a free port and hand each request to `take`, on the connection's thread.
/// `file` says which port, with the token that must be a connection's first line.
pub fn start(file: &Path, take: impl Fn(Request) + Clone + Send + 'static) -> Result<()> {
    start_in(file, None, take)
}

pub fn start_in(
    file: &Path,
    native_dir: Option<&Path>,
    take: impl Fn(Request) + Clone + Send + 'static,
) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let token = token()?;
    let port = listener.local_addr()?.port();
    let mut about = json!({ "port": port, "token": token, "pid": std::process::id() });
    if let Some(dir) = native_dir {
        about["native_dir"] = json!(dir);
    }
    tell(file, &about)?;
    std::thread::spawn(move || {
        for (from, stream) in (1..).zip(listener.incoming().flatten()) {
            let (take, token) = (take.clone(), token.clone());
            let serve = move || {
                let stream = Arc::new(stream);
                let (mut lines, mut first) = (BufReader::new(&*stream), Vec::new());
                // Whoever has no token may send a line without an end.
                let read = (&mut lines).take(256).read_until(b'\n', &mut first);
                if read.is_err() || first.trim_ascii() != token.as_bytes() {
                    return;
                }
                let lines = lines.split(b'\n').map_while(Result::ok);
                let owed = Arc::new(AtomicUsize::new(0));
                let to = Ends(stream.clone(), from, owed.clone());
                let answer = in_order(
                    move |line| write_reply(&to.0, line, Instant::now() + REPLY_WAIT),
                    owed.clone(),
                );
                CONNECTIONS.lock().unwrap().0.push(stream.clone());
                let mut streams = STREAMS.lock().unwrap();
                streams.retain(|s| s.strong_count() > 0);
                streams.push(Arc::downgrade(&stream));
                drop(streams);
                let mut forms = Forms::default();
                for line in lines {
                    let prompt = answer.clone();
                    let (answer, still) = (answer.clone(), owed.clone());
                    let answer = move |line: &str| {
                        if line != " " {
                            still.fetch_sub(1, Relaxed);
                        }
                        answer(line)
                    };
                    let mut request = Request::new(&line, from, Box::new(answer));
                    if !forms.receive(&mut request, prompt) {
                        continue;
                    }
                    if request.value.get("id").is_some() {
                        owed.fetch_add(1, Relaxed);
                    }
                    take(request);
                }
                drop(forms);
                let mut connections = CONNECTIONS.lock().unwrap();
                connections.0.retain(|s| !Arc::ptr_eq(s, &stream));
                connections.1 = awake();
                drop(connections);
                // It may only have finished sending. A space that can't be written tells.
                while owed.load(Relaxed) > 0 {
                    std::thread::sleep(STOP_GRACE / 2);
                    let _ = answer(" ");
                }
                QUEUE.lock().unwrap().gone.retain(|g| *g != from);
            };
            // Without memory for a thread this connection ends, and the next one may have more luck.
            let _ = std::thread::Builder::new().spawn(serve);
        }
    });
    Ok(())
}

#[test]
fn a_first_line_without_an_end_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("port");
    start(&file, |_| ()).unwrap();
    let about: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let port = about["port"].as_u64().unwrap() as u16;
    let mut to = TcpStream::connect(("127.0.0.1", port)).unwrap();
    to.set_read_timeout(Some(REPLY_WAIT)).unwrap();
    to.write_all(&[b'x'; 300]).unwrap();
    let end = to.read(&mut [0]).map_err(|e| e.kind());
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset};
    assert!(matches!(
        end,
        Ok(0) | Err(ConnectionAborted | ConnectionReset)
    ));
}

/// Where whoever uses the port looks for changes that were not saved.
pub static NOTE: OnceLock<PathBuf> = OnceLock::new();

/// The engine that has `folder` for itself writes that note when this program is killed. It only has to
/// add the copy to what it finds here.
pub fn leave_note(folder: &Path, mut about: Value) {
    if let Some(file) = NOTE.get() {
        about["file"] = json!(file);
        let _ = std::fs::write(folder.join("unsaved.json"), about.to_string());
    }
}

/// Put `about` into `file`, which nobody sees half written.
pub fn tell(file: &Path, about: &Value) -> Result<()> {
    put(file, about.to_string().as_bytes())
}

/// Put `data` into `file`, also on the disk before anybody sees it there.
pub(crate) fn put(file: &Path, data: &[u8]) -> Result<()> {
    let mut part = tempfile::Builder::new().make_in(file.parent().unwrap_or(file), private)?;
    part.write_all(data)?;
    part.as_file().sync_all()?;
    let mut part = part.into_temp_path();
    // While somebody reads the old one Windows does not replace it.
    let mut left = 50;
    loop {
        match part.persist(file) {
            Err(e) if left > 0 => {
                part = e.path;
                left -= 1;
            }
            done => return done.map_err(Into::into),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A new file that only this user can open.
#[cfg(target_os = "macos")]
fn private(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn private(path: &Path) -> Result<File> {
    use std::io::Error;
    use std::os::windows::{ffi::OsStrExt, io::FromRawHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Security::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut token, mut user, mut acl) = (null_mut(), [0u64; 16], [0u32; 32]);
    let (user_size, acl_size) = (size_of_val(&user) as u32, size_of_val(&acl) as u32);
    let mut got = 0;
    // SAFETY: buffers of the lengths they are given, which hold one user and one entry.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(Error::last_os_error());
        }
        let to = user.as_mut_ptr().cast();
        let known = GetTokenInformation(token, TokenUser, to, user_size, &mut got);
        CloseHandle(token);
        let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let acl = acl.as_mut_ptr().cast();
        let mut rights: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: (&raw mut rights).cast(),
            bInheritHandle: FALSE,
        };
        if known == 0
            || InitializeAcl(acl, acl_size, ACL_REVISION) == 0
            || AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, sid) == 0
            || InitializeSecurityDescriptor(security.lpSecurityDescriptor, 1) == 0
            || SetSecurityDescriptorDacl(security.lpSecurityDescriptor, TRUE, acl, FALSE) == 0
        {
            return Err(Error::last_os_error());
        }
        let (access, none) = (FILE_GENERIC_WRITE, null_mut());
        let file = CreateFileW(name.as_ptr(), access, 0, &security, CREATE_NEW, 0, none);
        if file == INVALID_HANDLE_VALUE {
            return Err(Error::last_os_error());
        }
        Ok(File::from_raw_handle(file))
    }
}
