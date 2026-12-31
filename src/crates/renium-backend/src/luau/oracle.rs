//! Test-only, behind the `oracle` feature: Studio's own components as an executable specification.
//!
//! `RENIUM_ORACLE` is `<port>;<prelude>`: a loopback port the test driver listens on and the Luau file every
//! plugin VM runs before its first module loads. The driver sends one JSON request per line and gets one JSON line
//! back: Luau in a chosen VM, the live Qt widgets, the Properties tree or an Explorer input event. The engine keeps stepping while the driver is connected.
use super::*;
use crate::qt;
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::TcpStream;

static PRELUDE: OnceLock<String> = OnceLock::new();
static TX: Mutex<Option<TcpStream>> = Mutex::new(None);
/// Chunks waiting for their VM: its global state, the request and the source.
static CHUNKS: Mutex<Vec<(usize, u64, String)>> = Mutex::new(Vec::new());

#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(flatten)]
    op: Op,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Op {
    Lua { vm: usize, src: String },
    Widgets,
    Tree { widget: usize },
    Input { widget: usize, event: Json },
}

pub fn start() {
    if crate::fs::isolate_dir().is_none() {
        return;
    }
    let Some(config) = crate::trace::env("RENIUM_ORACLE") else {
        return;
    };
    let connect = || -> Result<TcpStream, Box<dyn std::error::Error>> {
        let (port, prelude) = config.split_once(';').ok_or("not <port>;<prelude>")?;
        let _ = PRELUDE.set(std::fs::read_to_string(prelude)?);
        let stream = TcpStream::connect(("127.0.0.1", port.parse()?))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(std::time::Duration::from_millis(300)))?;
        *TX.lock().unwrap() = Some(stream.try_clone()?);
        Ok(stream)
    };
    match connect() {
        Ok(stream) => drop(std::thread::spawn(move || serve(stream))),
        Err(e) => crate::trace::fault(crate::worker::code::REQUEST, &format!("oracle: {e}")),
    }
}

fn serve(stream: TcpStream) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    loop {
        let read = reader.read_until(b'\n', &mut buf);
        if crate::frame::session_started() {
            crate::frame::hold(1000);
        }
        match read {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => return,
        }
        match serde_json::from_slice(&buf) {
            Ok(Request { id, op }) => {
                if let Op::Lua { vm, src } = op {
                    CHUNKS.lock().unwrap().push((vm, id, src));
                } else if let Err(e) = qt::on_main(move || answer(id, on_main(op))) {
                    answer(id, Err(e));
                }
            }
            Err(e) => answer(0, Err(e.to_string())),
        }
        buf.clear();
    }
}

fn write(line: &str) {
    if let Some(tx) = TX.lock().unwrap().as_mut() {
        let _ = tx.write_all(format!("{line}\n").as_bytes());
    }
}

fn answer(id: u64, result: Result<Json, String>) {
    write(
        &match result {
            Ok(value) => json!({ "id": id, "ok": value }),
            Err(e) => json!({ "id": id, "err": e }),
        }
        .to_string(),
    );
}

// ---------------------------------------------------------------------------------------
// Luau.

/// Run the prelude in a VM the bridge has just met, before the first module it requires.
pub fn boot(l: L) {
    let Some(prelude) = PRELUDE.get() else { return };
    if let Err(e) = run(l, |t| {
        let (s, a) = (S(t), api());
        compiled(s, prelude);
        unsafe { (a.createtable)(t, 0, 4) };
        let native = s.top();
        for (name, f) in [
            (c"poll", poll as CFn),
            (c"write", lua_write),
            (c"compile", compile),
        ] {
            unsafe { (a.pushcclosurek)(t, f, c"oracle".as_ptr(), 0, std::ptr::null()) };
            s.set(native, name);
        }
        s.num(global_of(t) as f64);
        s.set(native, c"vm");
        unsafe { (a.call)(t, 1, 0) };
    }) {
        line(format_args!("oracle: vm {:#x}: {e}", global_of(l)));
    }
}

/// `poll()`: the next chunk for this VM, as its request and source.
unsafe extern "C-unwind" fn poll(l: L) -> c_int {
    let vm = global_of(l);
    let next = {
        let mut chunks = CHUNKS.lock().unwrap();
        let i = chunks.iter().position(|c| c.0 == vm);
        i.map(|i| chunks.remove(i))
    };
    let Some((_, id, src)) = next else { return 0 };
    S(l).num(id as f64);
    S(l).str(&src);
    2
}

/// `write(json)`: one line for the driver.
unsafe extern "C-unwind" fn lua_write(l: L) -> c_int {
    write(&S(l).text(1).unwrap_or_default());
    0
}

// ---------------------------------------------------------------------------------------
// Qt, on the engine's main thread.

const WIDGETS: &str = "Qt5Widgets.dll";

fn on_main(op: Op) -> Result<Json, String> {
    match op {
        Op::Lua { .. } => unreachable!("runs in its VM"),
        Op::Widgets => widgets(),
        Op::Tree { widget } => {
            verify(widget, PROPERTIES)?;
            tree(widget)
        }
        Op::Input { widget, event } => {
            verify(widget, EXPLORER)?;
            let event = event.to_string();
            let event = serde_json::from_str(&event).map_err(|e| e.to_string())?;
            crate::plugins::input(widget, event, "").map(|()| Json::Null)
        }
    }
}

const PROPERTIES: &str = "PropertiesWidget::RobloxPropertiesTreeWidget";
const EXPLORER: &str = "RBX::Studio::QEngineWidget";

fn verify(widget: usize, class: &str) -> Result<(), String> {
    if !qt::widgets()?.contains(&widget) || qt::class_name(widget)? != class {
        return Err(format!("lost {class}"));
    }
    Ok(())
}

/// Take the `QString` a Qt function returned through a hidden slot.
fn taken(s: *mut c_void) -> String {
    // SAFETY: an owned QString's d-pointer.
    unsafe {
        let text = qt::borrowed((&raw const s).cast());
        qt::drop_string(s);
        text
    }
}

fn widgets() -> Result<Json, String> {
    let mut out = Vec::new();
    for w in qt::widgets()? {
        let class = qt::class_name(w)?;
        if matches!(class.as_str(), PROPERTIES | EXPLORER) {
            out.push(json!({"id":w,"class":class,"name":qt::object_name(w)?}));
        }
    }
    Ok(Json::Array(out))
}

/// Both columns and per-item visibility, including descendants of collapsed rows.
fn tree(widget: usize) -> Result<Json, String> {
    struct Item {
        count: extern "C" fn(usize) -> i32,
        child: extern "C" fn(usize, i32) -> usize,
        text: extern "C" fn(usize, *mut *mut c_void, i32),
        hidden: extern "C" fn(usize) -> bool,
    }
    impl Item {
        fn read(&self, item: usize) -> Json {
            let text = |column| {
                let mut s = std::ptr::null_mut();
                (self.text)(item, &mut s, column);
                taken(s)
            };
            let name = text(0);
            let value = (name == "ClassName").then(|| text(1));
            let children: Vec<_> = (0..(self.count)(item))
                .map(|i| self.read((self.child)(item, i)))
                .collect();
            json!({
                "name": name, "value": value, "hidden": (self.hidden)(item), "children": children,
            })
        }
    }
    let b = |name: &str| name.replace('$', "QTreeWidgetItem@@QEB");
    let item = Item {
        count: qt::bind_dyn(WIDGETS, &b("?childCount@$AHXZ"))?,
        child: qt::bind_dyn(WIDGETS, &b("?child@$APEAV1@H@Z"))?,
        text: qt::bind_dyn(WIDGETS, &b("?text@$A?AVQString@@H@Z"))?,
        hidden: qt::bind_dyn(WIDGETS, &b("?isHidden@$A_NXZ"))?,
    };
    let count: extern "C" fn(usize) -> i32 =
        qt::bind_dyn(WIDGETS, "?topLevelItemCount@QTreeWidget@@QEBAHXZ")?;
    let top: extern "C" fn(usize, i32) -> usize = qt::bind_dyn(
        WIDGETS,
        "?topLevelItem@QTreeWidget@@QEBAPEAVQTreeWidgetItem@@H@Z",
    )?;
    Ok((0..count(widget))
        .map(|i| item.read(top(widget, i)))
        .collect())
}
