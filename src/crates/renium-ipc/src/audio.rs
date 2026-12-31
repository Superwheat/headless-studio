//! AudioActions/Src/Util/WiringUtil. Only this set participates in Insert and Wire Up.
pub const NODES: &[(&str, bool, bool)] = &[
    ("AudioPlayer", false, true),
    ("AudioDeviceInput", false, true),
    ("AudioDeviceOutput", true, false),
    ("AudioEmitter", true, false),
    ("AudioListener", false, true),
    ("AudioChorus", true, true),
    ("AudioCompressor", true, true),
    ("AudioDistortion", true, true),
    ("AudioEcho", true, true),
    ("AudioEqualizer", true, true),
    ("AudioFader", true, true),
    ("AudioFilter", true, true),
    ("AudioFlanger", true, true),
    ("AudioLimiter", true, true),
    ("AudioPitchShifter", true, true),
    ("AudioReverb", true, true),
    ("AudioAnalyzer", true, false),
    ("Wire", false, false),
];

pub fn pins(class: &str) -> (bool, bool) {
    NODES
        .iter()
        .find(|n| n.0 == class)
        .map_or((false, false), |n| (n.1, n.2))
}

// Two effects can be connected either way. Prefer selection order.
pub fn endpoints(a: &str, b: &str) -> Option<[usize; 2]> {
    let (a_in, a_out) = pins(a);
    let (b_in, b_out) = pins(b);
    if a_out && b_in {
        Some([0, 1])
    } else if b_out && a_in {
        Some([1, 0])
    } else {
        None
    }
}
