//! AdaptiveAnimationTools.HandAutomapper.
use super::*;

const FINGERS: [&str; 5] = ["Thumb", "Index", "Middle", "Ring", "Pinky"];

struct Candidate {
    id: u64,
    depth: usize,
    finger: Option<usize>,
    digit: Option<usize>,
    side: Option<&'static str>,
}

impl Candidate {
    fn parse(id: u64, depth: usize, name: &str) -> Self {
        let name = name.to_ascii_lowercase();
        let side = if name.contains("left") {
            Some("Left")
        } else if name.contains("right") {
            Some("Right")
        } else {
            name.split(|c: char| c.is_ascii_punctuation() || c.is_ascii_whitespace())
                .find_map(|s| match s {
                    "l" => Some("Left"),
                    "r" => Some("Right"),
                    _ => None,
                })
        };
        let finger = [
            "thumb", "index", "middle", "ring", "pinky", "little", "pinkie", "finger",
        ]
        .iter()
        .position(|&part| name.contains(part))
        .map(|i| if i == 7 { 2 } else { i.min(4) });
        let digit = name
            .match_indices("finger")
            .find_map(|(i, _)| match name.as_bytes().get(i + 6..i + 8)? {
                [b'0'..=b'9', n @ b'0'..=b'9'] => Some(usize::from(*n - b'0') + 1),
                _ => None,
            })
            .or_else(|| {
                name.rsplit(|c: char| !c.is_ascii_digit())
                    .filter_map(|s| s.parse().ok())
                    .find(|&n| n > 0)
            });
        Self {
            id,
            depth,
            finger,
            digit,
            side,
        }
    }

    fn score(&self, finger: usize, digit: usize, side: &str) -> f64 {
        let mut score = match self.finger {
            Some(f) if f == finger => 3.,
            Some(_) => -5.,
            None => 0.,
        };
        score += match self.digit {
            Some(d) if d == digit => 2.,
            Some(_) => -3.,
            None => 0.,
        };
        score += match self.side {
            Some(s) if s == side => 1.,
            Some(_) => -10.,
            None => 0.,
        };
        if self.finger == Some(finger) {
            score += (1. - self.depth.abs_diff(digit) as f64 * 0.3).max(0.);
        }
        score
    }
}

fn descendants(s: S, objs: c_int, wrist: u64) -> Vec<Candidate> {
    let base = s.top();
    let mut seen = HashSet::new();
    let mut stack = vec![(wrist, 0)];
    let mut out = Vec::new();
    while let Some((id, depth)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        s.truncate(base);
        let item = instance_with(s, objs, id);
        if depth > 0 {
            out.push(Candidate::parse(id, depth, &name(s, item)));
        }
        let parent = if is_a(s, item, "Motor6D") {
            s.field(item, c"Part1")
        } else if is_a(s, item, "AnimationConstraint") {
            s.field(item, c"Parent")
        } else {
            item
        };
        if s.kind(parent) == T_NIL {
            continue;
        }
        let start = stack.len();
        each(s, s.method(parent, c"GetChildren", 1, |_| 0), |child| {
            if is_a(s, child, "Motor6D")
                || is_a(s, child, "Bone")
                || is_a(s, child, "AnimationConstraint")
            {
                let child = id_of(s, child);
                if !seen.contains(&child) {
                    stack.push((child, depth + 1));
                }
            }
        });
        stack[start..].reverse();
    }
    s.truncate(base);
    out
}

// Equal scores and depths are common. Use the VM's own table.sort for its tie order.
pub(super) fn order<T>(s: S, items: &[T], key: impl Fn(&T) -> f64) -> Vec<usize> {
    if items.len() < 2 {
        return (0..items.len()).collect();
    }
    unsafe extern "C-unwind" fn less(l: L) -> c_int {
        let s = S(l);
        unsafe {
            (api().rawgeti)(l, GLOBALS - 1, s.number(1) as c_int);
            (api().rawgeti)(l, GLOBALS - 1, s.number(2) as c_int);
            (api().pushboolean)(l, (s.number(-2) < s.number(-1)) as c_int);
        }
        1
    }
    let base = s.top();
    unsafe {
        (api().createtable)(s.0, items.len() as c_int, 0);
        let indices = s.top();
        (api().createtable)(s.0, items.len() as c_int, 0);
        let keys = s.top();
        for (i, item) in items.iter().enumerate() {
            let i = i as i64 + 1;
            s.int(i);
            s.int(i);
            (api().rawset)(s.0, indices);
            s.int(i);
            s.num(key(item));
            (api().rawset)(s.0, keys);
        }
        s.call_global(c"table", c"sort", 0, |s| {
            s.dup(indices);
            s.dup(keys);
            (api().pushcclosurek)(s.0, less, c"less".as_ptr(), 1, std::ptr::null());
            2
        });
        let mut result = Vec::with_capacity(items.len());
        each(s, indices, |index| {
            result.push(s.number(index) as usize - 1)
        });
        s.truncate(base);
        result
    }
}

pub(super) fn setup(s: S, objs: c_int, hand: u64, wrist: u64, side: &str) -> bool {
    let base = s.top();
    let hand = instance_with(s, objs, hand);
    let assign = |slot: usize, id: Option<u64>| {
        let label = rig_label(s, &format!("{}{}", FINGERS[slot / 3], slot % 3 + 1));
        s.method(hand, c"SetJoint", 0, |s| {
            s.dup(label);
            if let Some(id) = id {
                instance_with(s, objs, id);
            } else {
                unsafe { (api().pushnil)(s.0) };
            }
            2
        });
        s.truncate(hand);
    };
    for slot in 0..15 {
        assign(slot, None);
    }
    let joints = descendants(s, objs, wrist);
    let mut used = HashSet::new();
    let mut filled = [false; 15];
    for finger in 0..5 {
        let chain: Vec<_> = joints
            .iter()
            .filter(|j| j.finger == Some(finger) && j.side.is_none_or(|s| s == side))
            .collect();
        let sorted = order(s, &chain, |j| j.depth as f64);
        for (i, &index) in sorted
            .iter()
            .skip(chain.len().saturating_sub(3))
            .enumerate()
        {
            let id = chain[index].id;
            let slot = 3 * finger + i;
            assign(slot, Some(id));
            used.insert(id);
            filled[slot] = true;
        }
    }
    let mut pairs = Vec::new();
    for (slot, &taken) in filled.iter().enumerate() {
        if !taken {
            for joint in &joints {
                if !used.contains(&joint.id) {
                    pairs.push((slot, joint.id, joint.score(slot / 3, slot % 3 + 1, side)));
                }
            }
        }
    }
    for index in order(s, &pairs, |p| -p.2) {
        let (slot, id, score) = pairs[index];
        if score < 2. {
            break;
        }
        if !filled[slot] && used.insert(id) {
            assign(slot, Some(id));
            filled[slot] = true;
        }
    }
    s.truncate(base);
    !used.is_empty()
}

// HrdTools needs fresh world frames after the wrist rolls. Reuse the native
// motor chain resolver, including its cache, within each pose snapshot.
pub(super) fn enforce(s: S, hand: c_int) {
    unsafe extern "C-unwind" fn world(l: L) -> c_int {
        let s = S(l);
        let objs = s.field(REGISTRY, c"renium.objs");
        body::joint_frame(s, objs, 2, 1, id_of(s, 1));
        1
    }
    s.truncate(hand);
    let rig = model(s, hand);
    let humanoid = by_class(s, rig, "Humanoid");
    let rotation = body::character_rotation(s, humanoid)
        .unwrap_or_else(|| s.field(s.global(c"CFrame"), c"identity"));
    s.field(s.field(REGISTRY, c"renium.lua"), c"_handPose");
    s.dup(hand);
    s.dup(rig);
    s.dup(rotation);
    unsafe {
        (api().pushcclosurek)(s.0, world, c"jointFrame".as_ptr(), 0, std::ptr::null());
        (api().call)(s.0, 4, 0);
    }
    s.truncate(hand);
}
