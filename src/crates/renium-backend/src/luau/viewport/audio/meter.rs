//! MeteringUtil, SoundEmitterUtil.search and MeterHold. The analyzers, graph
//! scratch space and peak history belong to the view's DataModel.
use super::*;
use avatar::{each, new_instance};

const UNKNOWN: &str = "AudioViewportVisualizationsMeterUnknownSources";
const HANG_TIME: f64 = 0.5;

pub(super) fn open(s: S, state: c_int) {
    define_flag(s.0, UNKNOWN);
    let unknown = emulation::flag(s.0, c"GetFastFlag", UNKNOWN);
    unsafe { (api().pushboolean)(s.0, unknown.into()) };
    s.set(state, c"meterUnknown");
    create_group(s, state, c"metering", "Metering");
    s.pop(1);
    unsafe { (api().createtable)(s.0, 0, 0) };
    s.set(state, c"queue");
    for (name, f) in [(c"inputs", inputs as CFn), (c"playing", playing)] {
        unsafe { (api().pushcclosurek)(s.0, f, name.as_ptr(), 0, std::ptr::null()) };
        s.set(state, name);
    }
}

fn disconnect(s: S, meter: c_int) {
    let signal = s.field(meter, c"WiringChanged");
    if s.kind(signal) != T_NIL {
        s.method(signal, c"Disconnect", 0, |_| 0);
    }
    s.pop(1);
}

pub(super) fn close(s: S, state: c_int) {
    let sources = s.field(state, c"sources");
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, sources) } != 0 {
        disconnect(s, s.top());
        s.pop(1);
    }
    clear_group(s, state, c"metering");
}

pub(super) fn remove(s: S, sources: c_int, item: c_int) {
    s.dup(item);
    unsafe { (api().rawget)(s.0, sources) };
    if s.kind(-1) == T_NIL {
        return;
    }
    let meter = s.top();
    disconnect(s, meter);
    let analyzer = s.field(meter, c"analyzer");
    if s.kind(analyzer) != T_NIL {
        s.method(analyzer, c"Destroy", 0, |_| 0);
    }
    s.dup(item);
    unsafe {
        (api().pushnil)(s.0);
        (api().rawset)(s.0, sources);
    }
}

fn wires(s: S, item: c_int) -> c_int {
    s.method(item, c"GetConnectedWires", 1, |s| {
        s.str("Input");
        1
    })
}

// A parallel tap on each distinct input, leaving the emitter's wires untouched.
fn sync_wires(s: S, emitter: c_int, analyzer: c_int) {
    unsafe { (api().createtable)(s.0, 0, 0) };
    let missing = s.top();
    each(s, wires(s, emitter), |wire| {
        let source = s.field(wire, c"SourceInstance");
        if s.kind(source) != T_NIL {
            s.dup(source);
            unsafe { (api().rawset)(s.0, missing) };
        }
    });
    s.truncate(missing);
    each(s, wires(s, analyzer), |wire| {
        let source = s.field(wire, c"SourceInstance");
        if s.kind(source) != T_NIL && contains(s, missing, source) {
            unsafe {
                (api().pushnil)(s.0);
                (api().rawset)(s.0, missing);
            }
        } else {
            s.method(wire, c"Destroy", 0, |_| 0);
        }
    });
    s.truncate(missing);
    unsafe { (api().pushnil)(s.0) };
    while unsafe { (api().next)(s.0, missing) } != 0 {
        let source = s.top();
        let wire = new_instance(s, "Wire");
        parent(s, wire, analyzer);
        s.dup(source);
        s.set(wire, c"SourceInstance");
        s.dup(analyzer);
        s.set(wire, c"TargetInstance");
        s.truncate(source - 1);
    }
    s.pop(1);
}

unsafe extern "C-unwind" fn wiring_changed(l: L) -> c_int {
    let s = S(l);
    s.truncate(0);
    sync_wires(s, GLOBALS - 1, GLOBALS - 2);
    0
}

fn analyzer(s: S, state: c_int, emitter: c_int, meter: c_int) -> c_int {
    let existing = s.field(meter, c"analyzer");
    if s.kind(existing) != T_NIL {
        return existing;
    }
    s.pop(1);
    let folder = s.field(s.field(state, c"metering"), c"folder");
    let analyzer = new_instance(s, "AudioAnalyzer");
    parent(s, analyzer, folder);
    unsafe { (api().pushboolean)(s.0, 0) };
    s.set(analyzer, c"SpectrumEnabled");
    s.dup(analyzer);
    s.set(meter, c"analyzer");
    sync_wires(s, emitter, analyzer);
    let signal = s.field(emitter, c"WiringChanged");
    s.method(signal, c"Connect", 1, |s| {
        s.dup(emitter);
        s.dup(analyzer);
        unsafe {
            (api().pushcclosurek)(
                s.0,
                wiring_changed,
                c"WiringChanged".as_ptr(),
                2,
                std::ptr::null(),
            )
        };
        1
    });
    s.set(meter, c"WiringChanged");
    s.truncate(existing - 1);
    s.field(meter, c"analyzer")
}

unsafe extern "C-unwind" fn inputs(l: L) -> c_int {
    wires(S(l), 1);
    1
}

unsafe extern "C-unwind" fn playing(l: L) -> c_int {
    let s = S(l);
    if is(s, 1, "AudioDeviceInput") {
        let active = flag(s, 1, c"Active") && !flag(s, 1, c"Muted");
        unsafe { (api().pushboolean)(l, active.into()) };
    } else {
        s.field(1, c"IsPlaying");
    }
    1
}

fn read(s: S, state: c_int, item: c_int, key: &CStr) -> bool {
    s.global(c"pcall");
    s.field(state, key);
    s.dup(item);
    unsafe {
        (api().call)(s.0, 2, 2);
        (api().toboolean)(s.0, -2) != 0
    }
}

#[derive(PartialEq, Eq)]
enum Playback {
    Stopped,
    Unknown,
    Playing,
}

// The array holds pending nodes and its hash keys mark visited nodes. A cycle
// isn't an unknown source. Only an unreadable leaf can produce Unknown.
fn playback(s: S, state: c_int, emitter: c_int) -> Playback {
    let queue = s.field(state, c"queue");
    let mut result = Playback::Stopped;
    let mut count = 0;
    let mut i = 0;
    while i <= count {
        s.truncate(queue);
        let item = if i == 0 {
            s.dup(emitter)
        } else {
            unsafe { (api().rawgeti)(s.0, queue, i) };
            s.top()
        };
        let mut unknown = false;
        if i != 0 {
            if read(s, state, item, c"playing") {
                if unsafe { (api().toboolean)(s.0, -1) } != 0 {
                    result = Playback::Playing;
                    break;
                }
            } else {
                unknown = !is(s, item, "AudioDeviceInput");
            }
            s.truncate(item);
        }
        if read(s, state, item, c"inputs") {
            each(s, s.top(), |wire| {
                let source = s.field(wire, c"SourceInstance");
                if s.kind(source) != T_NIL {
                    unknown = false;
                    if !contains(s, queue, source) {
                        insert(s, queue, source, false);
                        count += 1;
                        s.int(count.into());
                        s.dup(source);
                        unsafe { (api().rawset)(s.0, queue) };
                    }
                }
            });
        }
        if unknown {
            result = Playback::Unknown;
        }
        i += 1;
    }
    s.truncate(queue);
    s.call_global(c"table", c"clear", 0, |s| {
        s.dup(queue);
        1
    });
    s.truncate(queue - 1);
    result
}

fn clear(s: S, meter: c_int) {
    if s.kind(s.field(meter, c"peak")) != T_NIL {
        for key in [c"peak", c"at", c"heard"] {
            unsafe { (api().pushnil)(s.0) };
            s.set(meter, key);
        }
    }
    s.pop(1);
}

pub(super) fn hide(s: S, meter: c_int) {
    s.truncate(meter);
    clear(s, meter);
    // Stopping playback only resets the level. Retire the name when the source
    // actually leaves the visible set so a stationary silent source stays idle.
    if s.kind(s.field(meter, c"name")) != T_NIL {
        unsafe { (api().pushnil)(s.0) };
        s.set(meter, c"name");
    }
}

fn hold(s: S, meter: c_int, level: f64, unknown: bool) -> Option<f64> {
    let now = s.number(s.call_global(c"os", c"clock", 1, |_| 0));
    if level > 0.0001 {
        s.num(now);
        s.set(meter, c"heard");
    }
    let peak = s.field(meter, c"peak");
    let held = if s.kind(peak) != T_NIL
        && s.number(peak) > level
        && now - s.number(s.field(meter, c"at")) < HANG_TIME
    {
        s.number(peak)
    } else {
        s.num(level);
        s.set(meter, c"peak");
        s.num(now);
        s.set(meter, c"at");
        level
    };
    if unknown {
        let heard = s.field(meter, c"heard");
        if s.kind(heard) == T_NIL || now - s.number(heard) >= HANG_TIME {
            return None;
        }
    }
    Some(held)
}

pub(super) fn level(s: S, state: c_int, item: c_int, meter: c_int, emitter: bool) -> Option<f64> {
    let (value, unknown) = if emitter {
        let analyzer = analyzer(s, state, item, meter);
        let playback = playback(s, state, item);
        let unknown = playback == Playback::Unknown;
        if playback == Playback::Stopped || unknown && !flag(s, state, c"meterUnknown") {
            clear(s, meter);
            return None;
        }
        (s.number(s.field(analyzer, c"PeakLevel")), unknown)
    } else {
        if !flag(s, item, c"IsPlaying") {
            clear(s, meter);
            return None;
        }
        (s.number(s.field(item, c"PlaybackLoudness")) / 1000., false)
    };
    hold(s, meter, value.clamp(0., 1.5), unknown)
}

// AudioSourceTracker.clearInactiveSourcesFromSelection filters only directly
// selected sources, never their parts or attachments. Preserve selection order.
pub(super) fn filter_selection(s: S, state: c_int, items: c_int) -> c_int {
    let count = unsafe { (api().objlen)(s.0, items) };
    let sources = s.field(state, c"sources");
    unsafe { (api().createtable)(s.0, count, 0) };
    let kept = s.top();
    let mut n = 0;
    for i in 1..=count {
        s.truncate(kept);
        unsafe { (api().rawgeti)(s.0, items, i) };
        let item = s.top();
        if is(s, item, "Sound") {
            if !flag(s, item, c"IsPlaying") {
                continue;
            }
        } else if is(s, item, "AudioEmitter") {
            s.dup(item);
            unsafe { (api().rawget)(s.0, sources) };
            let playing = if s.kind(-1) != T_NIL && flag(s, state, c"meterUnknown") {
                level(s, state, item, s.top(), true).is_some()
            } else {
                playback(s, state, item) == Playback::Playing
            };
            if !playing {
                continue;
            }
        }
        n += 1;
        s.int(n.into());
        s.dup(item);
        unsafe { (api().rawset)(s.0, kept) };
    }
    s.truncate(kept);
    if n != count {
        s.method(s.service(c"Selection"), c"Set", 0, |s| {
            s.dup(kept);
            1
        });
    }
    kept
}
