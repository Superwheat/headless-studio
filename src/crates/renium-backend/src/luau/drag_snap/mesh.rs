//! DraggerFramework/Utility/blackboxFindClosestMeshEdge. Probe the actual
//! collision surface in four tangent directions, then bound its nearest seam.
use super::*;

fn cross([a, b, c]: V, [x, y, z]: V) -> V {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

fn offset(p: V, n: V, t: f32) -> V {
    std::array::from_fn(|i| p[i] + n[i] * t)
}

fn length(v: V) -> f32 {
    dot(v, v).sqrt()
}

#[derive(Clone, Copy)]
struct Hit {
    at: V,
    normal: V,
    distance: f32,
}

const GAP: f32 = 0.01;

fn endpoints(
    p: V,
    normal: V,
    right: V,
    up: V,
    reach: f32,
    cast: impl Fn(V, V) -> Option<Hit>,
) -> Option<[V; 2]> {
    // Both searches walk outwards on a line just above the surface. On
    // the first miss cast back towards the original point from underneath.
    let explore = |origin: V, n: V, dir: V, limit: f32| {
        let start = offset(origin, n, GAP);
        let mut step = GAP;
        for _ in 0..14 {
            if limit < step {
                break;
            }
            let at = offset(start, dir, step);
            let depth = cast(at, n.map(|x| -2. * GAP * x)).map(|h| h.distance);
            if depth.is_none_or(|d| d > 2. * GAP) {
                let back = offset(at, n, -depth.unwrap_or(2. * GAP));
                return cast(back, sub(origin, back));
            }
            step *= 2.28;
        }
        None
    };
    let x = if length(cross(right, normal)) < GAP {
        up
    } else {
        right
    };
    let y = unit(cross(x, normal));
    let x = cross(normal, y);
    let start = offset(p, normal, GAP);
    let mut best = f32::INFINITY;
    let mut other = None;
    for dir in [y, x, y.map(|v| -v), x.map(|v| -v)] {
        let direct = cast(start, dir.map(|v| v * reach));
        let limit = direct.map_or(f32::INFINITY, |h| h.distance);
        if let Some(h) = direct
            && dot(h.normal, normal) < 0.5
            && limit < best
        {
            other = Some(h);
            best = limit;
        }
        if let Some(h) = explore(p, normal, dir, limit)
            && dot(h.normal, normal) < 0.5
        {
            let d = length(sub(h.at, start));
            if d < best {
                other = Some(h);
                best = d;
            }
        }
    }

    // intersectPlanePlane and exploreEdge. Use the same signed direction
    // for both ends so the returned edge runs from the positive end to the negative.
    let h = other?;
    let axis = unit(cross(normal, h.normal));
    if !axis[0].is_finite() {
        return None;
    }
    let a = unit(cross(normal, axis));
    let b = unit(cross(h.normal, axis));
    let k = dot(a, b);
    let delta = sub(p, h.at);
    let origin = offset(h.at, b, (dot(delta, b) - k * dot(delta, a)) / (1. - k * k));
    let n = unit(offset(normal, h.normal, 1.));
    let start = offset(origin, n, GAP);
    let lateral = [p, h.at].map(|v| {
        let d = sub(v, origin);
        unit(offset(d, axis, -dot(d, axis)))
    });
    let mut ends = [[0.; 3]; 2];
    for (end, sign) in ends.iter_mut().zip([1., -1.]) {
        let dir = axis.map(|v| v * sign);
        let along = |hit: Hit| dot(sub(hit.at, origin), hit.normal) / dot(dir, hit.normal);
        let mut limit = f32::INFINITY;
        for v in lateral {
            if let Some(hit) = cast(offset(start, v, GAP), dir.map(|x| x * reach)) {
                limit = limit.min(along(hit));
            }
        }
        if let Some(hit) = explore(origin, n, dir, limit)
            && dot(hit.normal, n) < 0.8
        {
            limit = limit.min(along(hit));
        }
        if !limit.is_finite() {
            return None;
        }
        *end = offset(origin, dir, limit);
    }
    Some(ends)
}

pub(in super::super) unsafe extern "C-unwind" fn mesh_edge(l: L) -> c_int {
    let s = S(l);
    let ws = s.global(c"workspace");
    let new = s.field(s.global(c"Vector3"), c"new");
    let vector = |idx| read_vec3(s, idx, [c"X", c"Y", c"Z"]);
    let cast = |origin: V, direction: V| {
        s.truncate(new);
        let hit = s.method(ws, c"Raycast", 1, |s| {
            for v in [origin, direction] {
                s.dup(new);
                for x in v {
                    s.num(x.into());
                }
                unsafe { (api().call)(l, 3, 1) };
            }
            s.dup(6);
            3
        });
        (s.kind(hit) != T_NIL).then(|| Hit {
            at: vector(s.field(hit, c"Position")),
            normal: vector(s.field(hit, c"Normal")),
            distance: s.number(s.field(hit, c"Distance")) as f32,
        })
    };
    let Some(ends) = endpoints(
        vector(1),
        vector(2),
        vector(3),
        vector(4),
        s.number(5) as f32,
        cast,
    ) else {
        return 0;
    };
    s.truncate(new);
    // Each leaves the table it was made with below it.
    let ends = ends.map(|p| push_with(s, 0, &Value::Vector3(p)));
    for p in ends {
        s.dup(p);
    }
    2
}
