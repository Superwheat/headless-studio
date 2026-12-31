//! AudioViewportVisualizations/GroundRingUtil and RolloffSpheresUtil.stepSweep.
//! A ray samples actual terrain or part tops. Split arcs at misses and drop-offs.
use super::*;
use std::f64::consts::TAU;

type Point = [f32; 3];
const SEGMENTS: usize = 48;
const STEP: usize = 8;

fn distance([x, y, z]: Point, [a, b, c]: Point) -> f64 {
    let (x, y, z) = (x - a, y - b, z - c);
    f64::from((x * x + y * y + z * z).sqrt())
}

struct Sweep {
    center: Point,
    radius: f64,
    workspace: c_int,
    params: c_int,
    direction: c_int,
    constructor: c_int,
}

impl Sweep {
    fn push(&self, s: S, p: Point) {
        s.dup(self.constructor);
        for v in p {
            s.num(v.into());
        }
        unsafe { (api().call)(s.0, 3, 1) };
    }

    fn sample(&self, s: S, x: f64, z: f64) -> Option<(Point, f64)> {
        let [a, b, c] = self.center.map(f64::from);
        let origin = [(a + x) as f32, (b + self.radius) as f32, (c + z) as f32];
        loop {
            s.truncate(self.direction);
            let hit = s.method(self.workspace, c"Raycast", 1, |s| {
                self.push(s, origin);
                s.dup(self.direction);
                s.dup(self.params);
                3
            });
            if s.kind(hit) == T_NIL {
                return None;
            }
            let part = s.field(hit, c"Instance");
            if !is(s, part, "Terrain") {
                if !is(s, part, "BasePart") {
                    return None;
                }
                if vector(s, s.field(part, c"Size"))
                    .into_iter()
                    .all(|d| d < 5.)
                {
                    s.method(self.params, c"AddToFilter", 0, |s| {
                        s.dup(part);
                        1
                    });
                    continue;
                }
            }
            if s.number(s.field(s.field(hit, c"Normal"), c"Y")) < 0.5 {
                return None;
            }
            let point = vector(s, s.field(hit, c"Position"));
            return Some((point, distance(point, self.center) - self.radius));
        }
    }

    // Scan inward for the first outside/inside pair. A miss invalidates the
    // bracket. Even after bisection a discontinuity must not produce a vertex.
    fn vertex(&self, s: S, i: usize) -> Option<Point> {
        let (sin, cos) = (i as f64 / SEGMENTS as f64 * TAU).sin_cos();
        let sample = |d: f64| self.sample(s, d * cos, d * sin);
        let tolerance = (self.radius / 2560.).max(0.01);
        let mut outside = None;
        for step in (0..=10).rev() {
            let mut inside = self.radius * f64::from(step) / 10.;
            let Some((point, error)) = sample(inside) else {
                outside = None;
                continue;
            };
            if error.abs() <= tolerance {
                return Some(point);
            }
            if error > 0. {
                outside = Some(inside);
                continue;
            }
            let Some(mut outer) = outside else { continue };
            for _ in 0..8 {
                let d = (inside + outer) * 0.5;
                let (point, error) = sample(d)?;
                if error.abs() <= tolerance {
                    return Some(point);
                }
                if error > 0. {
                    outer = d;
                } else {
                    inside = d;
                }
            }
            return None;
        }
        None
    }
}

fn vertex(s: S, ring: c_int, i: usize) -> Option<Point> {
    unsafe { (api().rawgeti)(s.0, ring, i as c_int + 1) };
    let p = (s.kind(-1) != T_NIL).then(|| vector(s, s.top()));
    s.pop(1);
    p
}

fn sweep(s: S, ring: c_int, center: Point, radius: f32, reset: bool) -> bool {
    let start = if reset {
        0
    } else {
        s.number(s.field(ring, c"next")) as usize
    };
    s.truncate(ring);
    if reset || s.kind(s.field(ring, c"params")) == T_NIL {
        let params = s.call_global(c"RaycastParams", c"new", 1, |_| 0);
        unsafe { (api().pushboolean)(s.0, 0) };
        s.set(params, c"IgnoreWater");
        s.field(s.field(s.global(c"Enum"), c"RaycastFilterType"), c"Exclude");
        s.set(params, c"FilterType");
        s.truncate(params);
        s.set(ring, c"params");
    }
    s.truncate(ring);
    let workspace = s.global(c"workspace");
    let params = s.field(ring, c"params");
    let constructor = s.field(s.global(c"Vector3"), c"new");
    let direction = push_with(s, 0, &Value::Vector3([0., -2. * radius, 0.]));
    let sweep = Sweep {
        center,
        radius: radius.into(),
        workspace,
        params,
        direction,
        constructor,
    };
    let mut changed = reset;
    let end = start + if reset { SEGMENTS } else { STEP };
    for i in start..end {
        let p = sweep.vertex(s, i);
        s.truncate(direction);
        if reset || p != vertex(s, ring, i) {
            s.int(i as i64 + 1);
            if let Some(point) = p {
                sweep.push(s, point);
            } else {
                unsafe { (api().pushnil)(s.0) };
            }
            unsafe { (api().rawset)(s.0, ring) };
            changed = true;
        }
    }
    s.truncate(ring);
    s.int((end % SEGMENTS) as i64);
    s.set(ring, c"next");
    // The full sweep's exclusions carry into the first incremental pass.
    if !reset && end == SEGMENTS {
        unsafe { (api().pushnil)(s.0) };
        s.set(ring, c"params");
    }
    changed
}

fn paths(s: S, ring: c_int, wire: c_int, points: &[Option<Point>; SEGMENTS], radius: f32) {
    let limit = TAU * f64::from(radius) / SEGMENTS as f64 * 1.5;
    let gap = |i: usize| {
        let prev = (i + SEGMENTS - 1) % SEGMENTS;
        points[prev]
            .zip(points[i])
            .is_none_or(|(a, b)| distance(a, b) > limit)
    };
    let add = |end: usize, count: usize, closed: bool| {
        if count < 2 {
            return;
        }
        s.method(wire, c"AddPath", 0, |s| {
            unsafe { (api().createtable)(s.0, count as c_int, 0) };
            let path = s.top();
            for (j, i) in (end - count..end).enumerate() {
                s.int(j as i64 + 1);
                unsafe {
                    (api().rawgeti)(s.0, ring, (i % SEGMENTS) as c_int + 1);
                    (api().rawset)(s.0, path);
                }
            }
            unsafe { (api().pushboolean)(s.0, closed.into()) };
            2
        });
    };
    let Some(start) = (0..SEGMENTS).find(|&i| gap(i)) else {
        return add(SEGMENTS, SEGMENTS, true);
    };
    let mut count = 0;
    for i in start..start + SEGMENTS {
        let j = i % SEGMENTS;
        if gap(j) {
            add(i, count, false);
            count = 0;
        }
        count += usize::from(points[j].is_some());
    }
    add(start + SEGMENTS, count, false);
}

pub(super) fn refresh(
    s: S,
    group: c_int,
    name: &CStr,
    center: Point,
    radius: f32,
    color: Point,
    reset: bool,
) -> bool {
    let mut ring = s.field(group, name);
    if s.kind(ring) == T_NIL {
        if radius <= 0. {
            return false;
        }
        unsafe { (api().createtable)(s.0, SEGMENTS as c_int, 3) };
        ring = s.top();
        s.dup(ring);
        s.set(group, name);
    }
    if radius > 0. && !sweep(s, ring, center, radius, reset) {
        return false;
    }
    let points = if radius > 0. {
        std::array::from_fn(|i| vertex(s, ring, i))
    } else {
        [None; SEGMENTS]
    };
    let mut wire = s.field(ring, c"wire");
    let new = s.kind(wire) == T_NIL;
    if points.iter().all(Option::is_none) {
        if !new {
            s.method(wire, c"Destroy", 0, |_| 0);
            unsafe { (api().pushnil)(s.0) };
            s.set(ring, c"wire");
        }
        return !new;
    }
    if new {
        wire = avatar::new_instance(s, "WireframeHandleAdornment");
        s.int(15);
        s.set(wire, c"Thickness");
        s.field(s.global(c"workspace"), c"Terrain");
        s.set(wire, c"Adornee");
        s.field(s.global(c"CFrame"), c"identity");
        s.set(wire, c"CFrame");
        unsafe { (api().pushboolean)(s.0, 0) };
        s.set(wire, c"AlwaysOnTop");
        s.int(0);
        s.set(wire, c"ZIndex");
        s.field(group, c"folder");
        s.set(wire, c"Parent");
        s.dup(wire);
        s.set(ring, c"wire");
    }
    push_with(s, 0, &Value::Color3(color));
    s.set(wire, c"Color3");
    s.truncate(wire);
    s.method(wire, c"Clear", 0, |_| 0);
    paths(s, ring, wire, &points, radius);
    true
}
