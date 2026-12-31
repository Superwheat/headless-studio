//! Native kernels on the engine's ReadVoxels tables. Keep the two 3D arrays local
//! to the edit VM so a brush sample never copies the voxel volume over the pipe.
use super::*;
#[path = "voxel_brush/generate.rs"]
pub(super) mod generate;
#[path = "voxel_brush/sculpt.rs"]
mod sculpt;

// Match colorMapPixels' bounded tile format for local import files. Only
// the thumbnail crosses the pipe, even for a multi-megabyte heightmap.
pub(super) unsafe extern "C-unwind" fn terrain_image(l: L) -> c_int {
    let s = S(l);
    let Ok(img) = image::load_from_memory(bytes(s, 1)) else {
        return 0;
    };
    let tile = img
        .resize_exact(128, 128, image::imageops::FilterType::Nearest)
        .into_rgba8();
    unsafe { (api().createtable)(l, 128 * 128, 0) };
    let table = s.top();
    for (i, p) in tile.pixels().enumerate() {
        s.int(i as i64 + 1);
        s.int(i64::from(u32::from_le_bytes(p.0)));
        unsafe { (api().rawset)(l, table) };
    }
    1
}

fn get(s: S, table: c_int, i: c_int) -> c_int {
    unsafe {
        (api().rawgeti)(s.0, table, i);
    }
    s.top()
}

fn material(s: S, index: c_int) -> f64 {
    if s.kind(index) == T_NUMBER {
        return s.number(index);
    }
    let v = s.field(index, c"Value");
    let id = s.number(v);
    s.pop(1);
    id
}

fn set(s: S, row: c_int, i: c_int, value: c_int) {
    unsafe {
        (api().pushinteger)(s.0, i);
        (api().pushvalue)(s.0, value);
        (api().rawset)(s.0, row);
    }
}

fn set_number(s: S, row: c_int, i: c_int, value: f64) {
    unsafe {
        (api().pushinteger)(s.0, i);
        (api().pushnumber)(s.0, value);
        (api().rawset)(s.0, row);
    }
}

// CalculateAutoMaterial retains the last non-air entry visited in the 3^3
// neighborhood. Search backwards so solid interiors usually need one read.
fn auto_material(s: S, point: [i32; 3], dims: [i32; 3], air: f64, fallback: i32) -> i32 {
    let top = s.top();
    let range = |i: usize| ((point[i] - 1).max(1)..=(point[i] + 1).min(dims[i])).rev();
    for x in range(0) {
        let plane = get(s, 3, x);
        for y in range(1) {
            let row = get(s, plane, y);
            for z in range(2) {
                let mat = get(s, row, z);
                if material(s, mat) != air {
                    return mat;
                }
                s.pop(1);
            }
            s.pop(1);
        }
        s.truncate(top);
    }
    fallback
}

// SmoothOperation normalizes the engine's SmoothRegion result a second time
// by brush strength, edge coverage and distance from the center.
fn smooth_occupancy(
    before: f64,
    after: f64,
    strength: f64,
    distance: Option<f64>,
    radius: f64,
) -> f64 {
    let mut delta = (after - before) * strength;
    if let Some(d) = distance {
        delta *= ((radius - d) / 4.).clamp(0., 1.);
        delta *= ((d / radius).min(1.) * std::f64::consts::FRAC_PI_2).cos();
    }
    (before + delta).clamp(0., 1.)
}

// TerrainVoxelChannels.transitionAtWithWaterMerge. A partial solid and
// water may coexist, but filling the last fraction displaces the water.
fn merge_water([slot, solid, water]: [f64; 3], target: f64, amount: f64) -> [f64; 3] {
    if target == 0. || amount <= 0. {
        [0.; 3]
    } else if target == 1. {
        if slot > 1. && solid > 0. && solid < 1. {
            [slot, solid, amount]
        } else {
            [0., 0., amount]
        }
    } else {
        [
            target,
            amount,
            if solid == 0. && amount < 1. {
                water
            } else {
                0.
            },
        ]
    }
}

fn write_channels(
    s: S,
    rows: [i32; 3],
    z: i32,
    voxel: [f64; 3],
    next: [f64; 3],
    used: &mut [bool; 64],
) {
    if next[0] > 1. && next[0] != voxel[0] {
        used[next[0] as usize] = true;
    }
    for ((row, n), old) in rows.into_iter().zip(next).zip(voxel) {
        if n != old {
            set_number(s, row, z, n);
        }
    }
}

fn mark_slots(s: S, used: [bool; 64]) {
    let slots = s.field(1, c"usedSlots");
    for (i, _) in used.iter().enumerate().filter(|(_, v)| **v) {
        set_number(s, slots, i as i32, i as f64);
    }
    s.pop(1);
}

// Project channels onto the neighborhood kernels' input and output buffers.
fn channel_buffers<const WRITE: bool>(s: S) {
    let len = |t| unsafe { (api().objlen)(s.0, t) };
    let reuse = WRITE || len(3) != 0;
    let layer = |table, i, size| {
        if reuse {
            return get(s, table, i);
        }
        unsafe { (api().createtable)(s.0, size, 0) };
        let t = s.top();
        set(s, table, i, t);
        t
    };
    let channels =
        [c"SolidMaterialIndex", c"SolidOccupancy", c"LiquidOccupancy"].map(|k| s.field(8, k));
    let mut used = [false; 64];
    for x in 1..=len(channels[0]) {
        let planes = channels.map(|t| get(s, t, x));
        let xy = [3, 4, 5, 6].map(|t| layer(t, x, len(planes[0])));
        for y in 1..=len(planes[0]) {
            let rows = planes.map(|p| get(s, p, y));
            let depth = len(rows[0]);
            let buffers = xy.map(|p| layer(p, y, depth));
            for z in 1..=depth {
                let voxel = rows.map(|r| s.number(get(s, r, z)));
                let [slot, solid, water] = voxel;
                let (id, occ) = if solid > 0. {
                    (slot, solid)
                } else {
                    (f64::from(water > 0.), water)
                };
                s.truncate(buffers[3]);
                if WRITE {
                    let target = s.number(get(s, buffers[2], z));
                    let amount = s.number(get(s, buffers[3], z)).clamp(0., 1.);
                    s.truncate(buffers[3]);
                    if id == target && occ == amount {
                        continue;
                    }
                    write_channels(
                        s,
                        rows,
                        z,
                        voxel,
                        merge_water(voxel, target, amount),
                        &mut used,
                    );
                } else {
                    for (r, n) in buffers.into_iter().zip([id, occ, id, occ]) {
                        set_number(s, r, z, n);
                    }
                }
            }
            s.truncate(xy[3]);
        }
        s.truncate(channels[2]);
    }
    if WRITE {
        mark_slots(s, used);
    }
    s.truncate(10);
}

// DrawOperation writes the fully covered core before clearing its antialiased edge.
fn erase_limit(radius: f64, minimum: f64) -> f64 {
    let d = radius - 4. * minimum;
    d * d.abs()
}

#[test]
fn draw_subtract_includes_the_partial_edge_only_on_the_second_write() {
    let d2 = 10.0_f64.powi(2);
    assert!(d2 > erase_limit(12., 1.));
    assert!(d2 <= erase_limit(12., 1. / 256.));
    assert!(erase_limit(2., 1.) < 0.);
}

fn edit_channels(s: S, tool: &str, channels: bool, replace: bool, ignore_water: bool) {
    let erase = tool == "Draw";
    let smooth = tool == "Smooth";
    let strength = s.number(s.field(1, c"strength"));
    let from = s.number(s.field(1, c"from")) as i32;
    let to = s.number(s.field(1, c"to")) as i32;
    let mask = s.number(s.field(1, c"mask")) as i32;
    let offset = [1, 2, 3].map(|i| s.number(get(s, 2, i)));
    s.truncate(8);
    let len = |t| unsafe { (api().objlen)(s.0, t) };
    let radius = f64::from(len(3)) * 2.;
    let minimum = if erase { s.number(6) } else { 0. };
    let edge = erase && minimum < 1.;
    if edge && mask == 0 {
        return;
    }
    let cutoff = erase_limit(radius, minimum);
    let core = erase_limit(radius, 1.);
    let water = (erase && !channels && ignore_water).then(|| material(s, 8));
    let mut used = [false; 64];
    let square = |axis: usize, i| (offset[axis] + 4. * f64::from(i - 1)).powi(2);
    for x in 1..=len(3) {
        let planes = [3, 4, 5].map(|t| get(s, t, x));
        let output = smooth.then(|| [7, 8].map(|t| get(s, t, x)));
        let plane_top = s.top();
        for y in 1..=len(planes[0]) {
            let rows = planes.map(|p| get(s, p, y));
            let result = output.map(|p| p.map(|t| get(s, t, y)));
            let row_top = s.top();
            let xy = square(0, x) + if mask == 1 { square(1, y) } else { 0. };
            for z in 1..=len(rows[0]) {
                let d2 = if mask == 0 { 0. } else { xy + square(2, z) };
                if erase {
                    if mask != 0 && (d2 > cutoff || (edge && d2 <= core)) {
                        continue;
                    }
                    if water.is_none_or(|id| material(s, get(s, rows[0], z)) != id) {
                        set(s, rows[0], z, 7);
                        set_number(s, rows[1], z, 0.);
                        if channels && !ignore_water {
                            set_number(s, rows[2], z, 0.);
                        }
                    }
                    s.truncate(row_top);
                    continue;
                }
                if d2 >= cutoff {
                    continue;
                }
                let voxel @ [slot, solid, water] = rows.map(|r| s.number(get(s, r, z)));
                let id = slot as i32;
                let missing =
                    from < 0 && id >= 2 && unsafe { (api().toboolean)(s.0, get(s, 6, id)) != 0 };
                // Paint deliberately replaces solids when the target is water.
                let transition = |target: i32, amount: f64| match target {
                    1 => [0., 0., amount],
                    _ => merge_water([slot, solid, water], f64::from(target), amount),
                };
                let next = if ignore_water && solid == 0. && water > 0. {
                    None
                } else if let Some(output) = result {
                    let before = if solid > 0. { solid } else { water };
                    let original = if solid > 0. {
                        id
                    } else {
                        i32::from(water > 0.)
                    };
                    let [material, after] = output.map(|r| s.number(get(s, r, z)));
                    let amount = smooth_occupancy(
                        before,
                        after,
                        strength,
                        (mask != 0).then(|| d2.sqrt()),
                        radius,
                    );
                    let target =
                        if amount != after && (material == 0. || after <= 0.) && amount >= 0.0625 {
                            original
                        } else {
                            material as i32
                        };
                    if original == target && amount == before {
                        None
                    } else {
                        Some(merge_water([slot, solid, water], f64::from(target), amount))
                    }
                } else if !replace {
                    let amount = if solid > 0. { solid } else { water };
                    (amount > 0.).then(|| transition(from, amount))
                } else {
                    match from {
                        0 if solid == 0. && water == 0. && to != 0 => Some(transition(to, 1.)),
                        1 if !ignore_water && water > 0. && to != 1 => {
                            Some(if to == 0 || solid > 0. {
                                [slot, solid, 0.]
                            } else {
                                [f64::from(to), water, 0.]
                            })
                        }
                        _ if solid > 0. && (from == id || missing) => Some(transition(to, solid)),
                        _ => None,
                    }
                };
                if let Some(next) = next {
                    write_channels(s, rows, z, voxel, next, &mut used);
                }
                s.truncate(row_top);
            }
            s.truncate(plane_top);
        }
        s.truncate(8);
    }
    if !erase {
        mark_slots(s, used);
    }
}

pub(super) unsafe extern "C-unwind" fn apply(l: L) -> c_int {
    let s = S(l);
    let flag = |key| {
        let v = s.field(1, key);
        let b = unsafe { (api().toboolean)(l, v) != 0 };
        s.pop(1);
        b
    };
    let channels = flag(c"channels");
    let tool = s.text(s.field(1, c"tool")).unwrap_or_default();
    let smooth = tool == "Smooth";
    let draw = tool == "Draw";
    let grow = flag(c"grow");
    let ignore_water = flag(c"ignoreWater");
    let replace = flag(c"replace");
    if (draw && !grow) || (channels && (smooth || tool == "Paint")) {
        edit_channels(s, &tool, channels, replace, ignore_water);
        return 0;
    }
    let size = s.number(s.field(1, c"size"));
    let mode = s.number(s.field(1, c"flattenMode"));
    let plane = s.number(11);
    let start = [12, 13, 14].map(|i| s.number(i));
    let shape = s.number(s.field(1, c"mask"));
    let strength = s.number(s.field(1, c"strength"));
    let offset = [1, 2, 3].map(|i| s.number(get(s, 2, i)));
    let [source, air, water] = [7, 9, 10].map(|i| material(s, i));
    s.truncate(10);
    if channels {
        channel_buffers::<false>(s);
    }
    if tool == "Sculpt" {
        let next = sculpt::Sculpt {
            grow,
            auto: flag(c"auto"),
            centered: flag(c"centered"),
            ignore_water,
            round: shape != 0.,
            offset,
            strength,
            size,
        }
        .apply(s, start);
        if channels {
            channel_buffers::<true>(s);
        }
        if let Some(position) = next {
            for n in position {
                s.num(n);
            }
            return 3;
        }
        return 0;
    }
    let len = |table| unsafe { (api().objlen)(l, table) };
    let width = len(3);
    let radius = f64::from(width) * 2.;
    let square = |axis: usize, i| (offset[axis] + 4. * f64::from(i - 1)).powi(2);
    for x in 1..=width {
        let planes = [3, 4, 5, 6].map(|t| get(s, t, x));
        let xx = square(0, x);
        let height = len(planes[0]);
        if tool == "Flatten" {
            let level = (plane.floor() as i32 + 1).clamp(1, height);
            let stop = ((plane.floor() - plane) * 256.).floor() / 256.;
            let depth = len(get(s, planes[0], 1));
            s.pop(1);
            // FlattenOperation sweeps each column towards the plane, using
            // the remaining occupancy budget for the next non-full cell.
            for z in 1..=depth {
                let xz = if shape == 0. { 0. } else { xx + square(2, z) };
                if xz >= radius * radius {
                    continue;
                }
                let weight = (xz.sqrt() / radius * std::f64::consts::FRAC_PI_2).cos();
                for grow in [true, false] {
                    if (grow && mode == 0.) || (!grow && mode == 1.) {
                        continue;
                    }
                    let mut amount = (strength * weight * size.ln() / 32.).max(1. / 256.);
                    let mut started = false;
                    for step in 0..height {
                        let y = if grow { 1 + step } else { height - step };
                        if (grow && y > level) || (!grow && y < level) {
                            break;
                        }
                        if shape == 1. && xz + square(1, y) >= radius * radius {
                            continue;
                        }
                        s.truncate(planes[3]);
                        let occ = s.number(get(s, get(s, planes[1], y), z));
                        if !started && occ == if grow { 0. } else { 1. } {
                            continue;
                        }
                        started = true;
                        if occ == if grow { 1. } else { 0. } {
                            continue;
                        }
                        let next = if grow { occ + amount } else { occ - amount };
                        amount = (next - next.clamp(0., 1.)).abs();
                        let mut next = next.clamp(0., 1.);
                        if y == level {
                            next = if grow { next.min(stop) } else { next.max(stop) };
                        }
                        let from = if grow && occ == 0. && y > 1 { y - 1 } else { y };
                        let mat = if !grow && next == 0. {
                            9
                        } else {
                            get(s, get(s, planes[0], from), z)
                        };
                        if (ignore_water && material(s, mat) == water) || next == occ {
                            break;
                        }
                        set(s, get(s, planes[2], y), z, mat);
                        set_number(s, get(s, planes[3], y), z, next);
                        if amount == 0. {
                            break;
                        }
                    }
                    s.truncate(planes[3]);
                }
            }
            s.truncate(10);
            continue;
        }
        for y in 1..=height {
            let rows = planes.map(|p| get(s, p, y));
            let xy = if shape == 1. { xx + square(1, y) } else { xx };
            let depth = len(rows[0]);
            for z in 1..=depth {
                let d2 = if shape == 0. { 0. } else { xy + square(2, z) };
                if !smooth && d2 >= radius * radius {
                    continue;
                }
                let mat = get(s, rows[0], z);
                let occ = get(s, rows[1], z);
                if !draw && ignore_water && material(s, mat) == water {
                    if smooth {
                        set(s, rows[2], z, mat);
                        set(s, rows[3], z, occ);
                    }
                } else if draw {
                    let density = if shape == 0. {
                        1.
                    } else {
                        ((radius - d2.sqrt()) / 4.).min(1.)
                    };
                    if density > s.number(occ) {
                        let nearest = auto_material(s, [x, y, z], [width, height, depth], air, mat);
                        set(s, rows[2], z, nearest);
                        set_number(s, rows[3], z, density);
                    }
                } else if smooth {
                    let before = s.number(occ);
                    let after = s.number(get(s, rows[3], z));
                    let next = smooth_occupancy(
                        before,
                        after,
                        strength,
                        (shape != 0.).then(|| d2.sqrt()),
                        radius,
                    );
                    if next != after {
                        set_number(s, rows[3], z, next);
                        let new_material = material(s, get(s, rows[2], z));
                        if (new_material == air || after <= 0.) && next >= 0.0625 {
                            set(s, rows[2], z, mat);
                        } else if next <= 0. {
                            set(s, rows[2], z, 9);
                        }
                    }
                } else {
                    if !replace || material(s, mat) == source {
                        set(s, rows[2], z, if replace { 8 } else { 7 });
                    }
                    if replace && source == air {
                        set_number(s, rows[3], z, 1.);
                    }
                }
                s.truncate(rows[3]);
            }
            s.truncate(planes[3]);
        }
        s.truncate(10);
    }
    if channels {
        channel_buffers::<true>(s);
    }
    0
}
