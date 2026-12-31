//! DragHelper.computeDragSnapping on a polygon. The chosen source decides
//! whether TargetGridView or TargetSoftSnapView owns the guide.
use super::*;
mod mesh;
pub(super) use mesh::mesh_edge;

// Utility/getGeometry emits vertices in -Z, -X, -Y bit order. Preserve the
// face and edge order: the first strictly closest projection breaks ties.
type V = [f32; 3];

fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}

fn unit(v: V) -> V {
    let length = dot(v, v).sqrt();
    v.map(|c| c / length)
}

// TransformHandlesImplementation.cframesAreWithinThreshold tests the position
// and each *column* of the orientation independently.
fn near(a: [f32; 12], b: [f32; 12], limit: f32) -> bool {
    [[0, 1, 2], [3, 6, 9], [4, 7, 10], [5, 8, 11]]
        .into_iter()
        .all(|indices| {
            let d = indices.map(|i| a[i] - b[i]);
            dot(d, d).sqrt() < limit
        })
}

fn intersects(s: S, value: c_int) -> bool {
    s.dup(1);
    s.dup(value);
    unsafe { (api().call)(s.0, 1, 1) };
    let hit = unsafe { (api().toboolean)(s.0, -1) != 0 };
    s.pop(1);
    hit
}

// After a rejected geometric pose, bisect in the original selection frame.
// Retain the engine's exact CFrame:Lerp results, including the rotation.
pub(super) unsafe extern "C-unwind" fn limit_transform(l: L) -> c_int {
    let s = S(l);
    let identity = read_cframe(s, 3);
    for _ in 0..=32 {
        s.truncate(3);
        let lo = s.field(2, c"low");
        let hi = s.field(2, c"high");
        let a = read_cframe(s, lo);
        if near(a, read_cframe(s, hi), 0.0005) {
            let local = if near(a, identity, 0.001) { 3 } else { lo };
            let center = s.field(2, c"center");
            let to_world = s.method(center, c"ToWorldSpace", 1, |s| {
                s.dup(local);
                1
            });
            let world = s.method(to_world, c"ToWorldSpace", 1, |s| {
                s.field(2, c"inverse");
                1
            });
            let prev = s.field(2, c"lastPose");
            if !near(read_cframe(s, world), read_cframe(s, prev), 0.001) {
                s.pop(1);
            }
            return 1;
        }
        let mid = s.method(lo, c"Lerp", 1, |s| {
            s.dup(hi);
            s.num(0.5);
            2
        });
        let hit = intersects(s, mid);
        s.set(2, if hit { c"high" } else { c"low" });
    }
    s.field(2, c"lastPose");
    1
}

// ExtrudeHandlesImplementation.updateScale / _binarySearchForGoodPartSize.
pub(super) unsafe extern "C-unwind" fn limit_scale(l: L) -> c_int {
    let s = S(l);
    let smallest = |i| {
        read_vec3(s, i, [c"X", c"Y", c"Z"])
            .into_iter()
            .map(|x| f64::from(x.abs()))
            .fold(f64::INFINITY, f64::min)
    };
    let size = smallest(3);
    let start = if size == 0. { 0. } else { smallest(2) / size };
    let mut lo = start;
    let mut hi = 1.;
    let mut blocked = true;
    for _ in 0..32 {
        let mid = (lo + hi) * 0.5;
        blocked = intersects(s, s.num(mid));
        s.pop(1);
        if blocked {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    if (lo - start).abs() < 0.001 / size.max(1.) {
        lo = start;
        blocked = true;
    }
    if blocked {
        s.dup(1);
        s.num(lo);
        unsafe { (api().call)(l, 1, 0) };
    }
    0
}

// Utility/getSoftSnaps. Project the selection's two exposed faces (one for
// extrusion), then walk the near and far faces of each side of the drag axis.
pub(super) unsafe extern "C-unwind" fn soft_snaps(l: L) -> c_int {
    let s = S(l);
    let scale = unsafe { (api().toboolean)(l, 3) != 0 };
    let half = s.number(4) * 0.5;
    let cast = |travel: f64, dir: f64, include: bool, reset: bool| {
        s.dup(1);
        s.num(travel);
        s.num(dir);
        unsafe {
            (api().pushboolean)(l, include as c_int);
            (api().pushboolean)(l, reset as c_int);
            (api().call)(l, 4, 2);
        }
        let hit = (s.kind(-2) == T_NUMBER).then(|| (s.number(-2), s.number(-1)));
        s.pop(2);
        hit
    };
    let mut offsets = [0.; 3];
    let mut n = 0;
    for sign in [-1., 1.].into_iter().skip(usize::from(scale)) {
        if let Some((distance, _)) = cast(sign * 400., -sign, true, true) {
            offsets[n] = (distance - 400.) * sign;
            n += 1;
        }
    }
    if scale && n == 0 {
        return 0;
    }
    if !scale && !offsets[..n].iter().any(|d| d.abs() < 0.001) {
        n += 1;
    }
    let mut seen = std::collections::HashSet::new();
    let mut add = |travel: f64| {
        for offset in &offsets[..n] {
            let distance = travel + offset;
            if seen.insert((distance * 1000. + 0.5).floor() as i64) {
                s.dup(2);
                s.num(distance);
                unsafe { (api().call)(l, 1, 0) };
            }
        }
    };
    for sign in [-1., 1.] {
        let mut travel = 0.;
        let mut count = 0.;
        let mut beyond = 500.;
        for reverse in [false, true] {
            let start = std::time::Instant::now();
            let mut first = true;
            let dir = if reverse { -sign } else { sign };
            while start.elapsed().as_secs_f64() <= 0.01 {
                let Some((distance, length)) = cast(travel * sign, dir, false, first) else {
                    break;
                };
                first = false;
                travel += if reverse { -distance } else { distance };
                if reverse && travel < -0.1 {
                    break;
                }
                add(travel * sign);
                if !reverse {
                    count += 1.;
                    beyond = length.min(500.);
                    if count >= half {
                        break;
                    }
                }
            }
            if !reverse && count != half {
                travel += beyond;
            }
        }
    }
    0
}

// getEdgeHotspot uses the face angle and includes midpoints. DragHelper's
// primitive surface uses plane distance and chooses only between endpoints.
pub(super) unsafe extern "C-unwind" fn primitive_edge(l: L) -> c_int {
    let s = S(l);
    let vec = |idx| read_vec3(s, idx, [c"X", c"Y", c"Z"]);
    let [x, y, z] = vec(1).map(|v| v * 0.5);
    let p = vec(2);
    let summon = s.kind(3) == T_NIL;
    let right = [1., 0., 0.];
    let down = [0., -1., 0.];
    let back = [0., 0., 1.];
    let left = [-1., 0., 0.];
    let front = [0., 0., -1.];
    #[rustfmt::skip]
    let (faces, edges): (&[(usize, V)], &[[usize; 2]]) = match s.number(4) as u8 {
        1 => ( // Wedge
            &[(0, right), (2, left), (4, down), (0, back), (2, unit([0., z, -y]))],
            &[[0,2], [0,5], [2,7], [4,5], [6,7], [4,6], [5,7], [0,4], [2,6]],
        ),
        2 => ( // CornerWedge
            &[(4, down), (1, right), (1, front), (1, unit([0., z, y])), (1, unit([-y, x, 0.]))],
            &[[4,5], [5,7], [7,6], [6,4], [1,5], [1,4], [1,7], [1,6]],
        ),
        _ => (
            &[(0, right), (2, left), (0, [0., 1., 0.]), (4, down), (0, back), (1, front)],
            &[[0,1], [2,3], [0,2], [1,3], [4,5], [6,7], [4,6], [5,7], [0,4], [1,5], [2,6], [3,7]],
        ),
    };
    let vertex = |i: usize| {
        [
            if i & 2 == 0 { x } else { -x },
            if i & 4 == 0 { y } else { -y },
            if i & 1 == 0 { z } else { -z },
        ]
    };
    let mut best = f32::INFINITY;
    let mut face = faces[0];
    for &(i, n) in faces {
        let d = sub(p, vertex(i));
        let score = dot(if summon { unit(d) } else { d }, n).abs();
        if score < best {
            best = score;
            face = (i, n);
        }
    }
    let normal = if summon { face.1 } else { vec(3) };
    let origin = vertex(face.0);
    let mut closest = None;
    best = f32::INFINITY;
    for &[i, j] in edges {
        let (a, b) = (vertex(i), vertex(j));
        let dir = unit(sub(b, a));
        let eligible = if summon {
            dot(dir, normal).abs() < 0.001
        } else {
            dot(sub(a, origin), normal) < 0.001 && dot(sub(b, origin), normal) < 0.001
        };
        if !eligible {
            continue;
        }
        let ap = sub(p, a);
        let t = dot(ap, dir);
        let d = sub(ap, dir.map(|v| v * t));
        let score = dot(d, d);
        if score < best {
            best = score;
            closest = Some((a, b, dir));
        }
    }
    let Some((a, b, dir)) = closest else { return 0 };
    let dist = |q| dot(sub(p, q), sub(p, q));
    let mut point = if dist(a) < dist(b) { a } else { b };
    if summon {
        let mid = std::array::from_fn(|i| (a[i] + b[i]) * 0.5);
        if dist(mid) < dist(point) {
            point = mid;
        }
    }
    let point = push_with(s, 0, &Value::Vector3(point));
    let dir = push_with(s, 0, &Value::Vector3(dir));
    s.dup(point);
    s.dup(dir);
    2
}

// PrecisionDragger.movePart: take the first strictly closest corner on each
// in-plane axis, starting at (-,-,-) with Z changing fastest. Leave Y alone.
pub(super) unsafe extern "C-unwind" fn workplane(l: L) -> c_int {
    let s = S(l);
    let grid = s.number(3);
    if grid == 0. {
        s.num(0.);
        s.num(0.);
        return 2;
    }
    let m = read_cframe(s, 1);
    let half = read_vec3(s, 2, [c"X", c"Y", c"Z"]).map(|v| v * 0.5);
    for i in [0, 2] {
        let [a, b, c] = [0, 1, 2].map(|j| half[j] * m[3 + 3 * i + j]);
        let mut best = 100.;
        let mut snap = 0.;
        for x in [-a, a] {
            for y in [-b, b] {
                for z in [-c, c] {
                    let p = f64::from(m[i] + (x + y + z));
                    let d = p - (p / grid + 0.5).floor() * grid;
                    if d.abs() < best {
                        best = d.abs();
                        snap = d;
                    }
                }
            }
        }
        s.num(snap);
    }
    2
}

// DragHelper #11/#12. Measure the arc from the nearer quadrant boundary.
// The sphere uses its full radius for arc length, even away from the equator.
pub(super) unsafe extern "C-unwind" fn curved_point(l: L) -> c_int {
    let s = S(l);
    let ball = unsafe { (api().toboolean)(l, 1) } != 0;
    let [x, y, z] = read_vec3(s, 2, [c"X", c"Y", c"Z"]).map(f64::from);
    let [a, b, c] = read_vec3(s, 3, [c"X", c"Y", c"Z"]).map(|v| f64::from(v) * 0.5);
    let r = if ball { a.min(b).min(c) } else { b.min(c) };
    let grid = s.number(4);
    let snap = |value: f64| {
        if grid > 0. {
            (value / grid + 0.5).floor() * grid
        } else {
            value
        }
    };
    let sign = |v| signed(1., v);
    let arc = |u: f64, v: f64, radius: f64| {
        let swap = v.abs() >= u.abs();
        let d = if ball { u.hypot(v) } else { r };
        let angle = (u.abs().max(v.abs()) / d).clamp(0., 1.).acos();
        let (sin, cos) = (snap(angle * r) / r).sin_cos();
        let (du, dv) = if swap { (sin, cos) } else { (cos, sin) };
        (sign(u) * du * radius, sign(v) * dv * radius)
    };
    let pos = if ball {
        let h = snap(y);
        let radius = (r * r - h * h).max(0.).sqrt();
        if radius < 0.25 * r || x.hypot(z) < 0.25 * r {
            [0., sign(y) * r, 0.]
        } else {
            let (x, z) = arc(x, z, radius);
            [x, h, z]
        }
    } else if (x.abs() - a).abs() < 0.001 {
        let edge = |v: f64| if v.abs() > r * 0.5 { sign(v) * r } else { 0. };
        [sign(x) * a, edge(y), edge(z)]
    } else {
        let (y, z) = arc(y, z, r);
        [sign(x) * a, y, z]
    };
    push_with(s, 0, &Value::Vector3(pos.map(|v| v as f32)));
    1
}

fn signed(face: f64, point: f64) -> f64 {
    if point == 0. {
        0.
    } else {
        face.copysign(point)
    }
}

fn axis(
    point: f64,
    center: f64,
    half: f64,
    face: f64,
    grid: f64,
    reach: f64,
) -> (f64, Option<f32>) {
    let mut soft = f64::INFINITY;
    let mut edge = 0.;
    if reach > 0. {
        let target = signed(face, point);
        // softSnapIntervals: ties keep the first source edge, then the first target.
        for from in [center - half, center, center + half] {
            for to in [target - face, target, target + face] {
                if (to - from).abs() < soft.abs() {
                    soft = to - from;
                    edge = to;
                }
            }
        }
    }
    let in_range = soft.abs() < reach;
    if grid > 0. {
        let delta = (point / grid + 0.5).floor() * grid - point;
        if !in_range || delta.abs() - soft.abs() < 0.01 {
            return (delta, None);
        }
    }
    if in_range {
        (soft, Some(edge as f32))
    } else {
        (0., None)
    }
}

pub(super) unsafe extern "C-unwind" fn surface(l: L) -> c_int {
    let s = S(l);
    let (grid, reach) = (s.number(1), s.number(2));
    // Pairs of X,Z components of the mouse, box center, box size and face size.
    let snap = |i| {
        axis(
            s.number(i),
            s.number(i + 2),
            s.number(i + 4) * 0.5,
            s.number(i + 6) * 0.5,
            grid,
            reach,
        )
    };
    let (x, sx) = snap(3);
    let (z, sz) = snap(4);
    if (sx.is_none() && sz.is_none()) || s.kind(11) == T_NIL {
        s.num(x);
        s.num(z);
        return 2;
    }

    // TargetSoftSnapView: each winning target edge spans the signed face.
    // Project before extending it, since the two midpoints can differ in depth.
    let m = read_cframe(s, 11);
    let cam = read_cframe(s, s.field(12, c"CFrame"));
    let fov = s.number(s.field(12, c"FieldOfView")).to_radians().sin();
    let factor = if s.kind(13) == T_NIL {
        0.05
    } else {
        0.033 * s.number(13)
    };
    let world = |x: f32, z: f32| -> [f32; 3] {
        std::array::from_fn(|i| (m[3 + i * 3] * x + m[5 + i * 3] * z) + m[i])
    };
    let mut out = [0; 4];
    let mut count = 0;
    for (edge, i) in [(sx, 4), (sz, 3)] {
        let Some(t) = edge else { continue };
        let span = signed(s.number(i + 6), s.number(i)) as f32;
        let (mut a, mut b) = if i == 4 {
            (world(t, 0.), world(t, span))
        } else {
            (world(0., t), world(span, t))
        };
        let depth: f32 = (0..3)
            .map(|j| ((a[j] + b[j]) * 0.5 - cam[j]) * -cam[5 + 3 * j])
            .sum();
        let scale = fov * f64::from(depth) * factor;
        // SingleSoftSnap returns a box at a coincident pair, otherwise a line.
        let end = if a == b {
            Value::Number(0.3 * scale)
        } else {
            let d: [f32; 3] = std::array::from_fn(|j| b[j] - a[j]);
            let length = d.iter().map(|x| x * x).sum::<f32>().sqrt();
            for j in 0..3 {
                let extra = d[j] / length * (1.5 * scale) as f32;
                a[j] -= extra;
                b[j] += extra;
            }
            Value::Vector3(b)
        };
        out[count] = push_with(s, 0, &Value::Vector3(a));
        out[count + 1] = push_with(s, 0, &end);
        count += 2;
    }
    s.num(x);
    s.num(z);
    for &idx in &out[..count] {
        s.dup(idx);
    }
    count as c_int + 2
}

// TargetGridView.getBasis and RulerView.renderRuler. Emit each segment once
// to both depth passes, with no intermediate list or per-tick closures.
pub(super) unsafe extern "C-unwind" fn ruler(l: L) -> c_int {
    let s = S(l);
    let (step, major) = (s.number(3), s.number(4));
    let ticks = |i| (s.number(i).abs() / step + 0.5).floor();
    for (i, j) in [(5, 6), (6, 5)] {
        let n = ticks(i);
        let base = ticks(j) * step;
        let axis = |k| if s.number(k) < 0. { -1. } else { 1. };
        let (u, v) = (axis(i), axis(j));
        let point = |a: f64, b: f64| {
            let (a, b) = ((a * u) as f32, (b * v) as f32);
            Value::Vector3(if i == 5 { [a, 0., b] } else { [b, 0., a] })
        };
        let line = |a, b| {
            let top = s.top();
            let a = push_with(s, 0, &a);
            let b = push_with(s, 0, &b);
            for wire in [1, 2] {
                s.method(wire, c"AddLine", 0, |s| {
                    s.dup(a);
                    s.dup(b);
                    2
                });
            }
            s.truncate(top);
        };
        line(point(0., base), point(n * step, base));
        if s.kind(i + 2) != T_NIL {
            line(point(n * step, base), point(s.number(i + 2), base));
        }
        if n + 1. >= 48. {
            line(point(0., 0.), point(n * step, 0.));
        } else {
            for k in 0..=n as u32 {
                let k = f64::from(k);
                let half = step * if k % major == 0. { 0.65 } else { 0.15 };
                line(point(k * step, base - half), point(k * step, base + half));
            }
        }
    }
    0
}

// DragHelper.getSurfaceMatrixForTerrain uses a world-aligned lattice. Project
// its rounded vertex back onto the tangent plane along the shortest axis ray.
pub(super) unsafe extern "C-unwind" fn terrain(l: L) -> c_int {
    let s = S(l);
    let p = read_vec3(s, 1, [c"X", c"Y", c"Z"]);
    let n = read_vec3(s, 2, [c"X", c"Y", c"Z"]);
    let step = s.number(3) as f32;
    let mut at = p;
    if step > 0. {
        at = p.map(|x| (x / step + 0.5).floor() * step);
        let depth: f32 = (0..3).map(|i| (p[i] - at[i]) * n[i]).sum();
        let mut best = f32::INFINITY;
        let mut axis = 0;
        for (i, v) in n.into_iter().enumerate() {
            let t = depth / v;
            if t.abs() <= best.abs() {
                best = t;
                axis = i;
            }
        }
        at[axis] += best;
    }
    // findClosestBasis keeps X, then Y, then Z on equal absolute dots.
    let mut least = 0;
    for i in [1, 2] {
        if n[i].abs() < n[least].abs() {
            least = i;
        }
    }
    let mut basis = [0.; 3];
    basis[least] = 1.;
    let pos = push_with(s, 0, &Value::Vector3(at));
    let axis = push_with(s, 0, &Value::Vector3(basis));
    s.dup(pos);
    s.dup(axis);
    2
}
