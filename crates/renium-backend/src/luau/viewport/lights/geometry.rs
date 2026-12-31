//! LightGuides/Utility. The wireframes are hollow and solid cylinders in
//! adornee space. Their local Z axes follow the face's CFrame.fromMatrix.
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2};

const THICKNESS: f64 = 0.1;
type V = [f64; 3];

pub(super) struct Cylinder {
    pub frame: [f32; 12],
    pub height: f64,
    pub radius: f64,
    pub inner: Option<f64>,
}

// Rows of the face transform, as signed indices into [x,y,z].
fn axes(face: u8) -> [i8; 3] {
    match face {
        0 => [3, 2, -1], // Right
        1 => [1, 3, -2], // Top
        2 => [1, 2, 3],  // Back
        3 => [-3, 2, 1],
        4 => [1, -3, 2],
        _ => [-1, 2, -3],
    }
}

fn frame(face: u8, pos: V, [rx, ry, rz]: V) -> [f32; 12] {
    // All rotations are X, Y, or Z followed by X.
    let (sx, cx) = rx.sin_cos();
    let (sy, cy) = ry.sin_cos();
    let (sz, cz) = rz.sin_cos();
    let rows = [
        [cz * cy, cz * sy * sx - sz * cx, cz * sy * cx + sz * sx],
        [sz * cy, sz * sy * sx + cz * cx, sz * sy * cx - cz * sx],
        [-sy, cy * sx, cy * cx],
    ];
    let mut out = [0.; 12];
    for (i, axis) in axes(face).into_iter().enumerate() {
        let j = axis.unsigned_abs() as usize - 1;
        let sign = axis.signum() as f64;
        out[i] = (pos[j] * sign) as f32;
        for k in 0..3 {
            out[3 + 3 * i + k] = (rows[j][k] * sign) as f32;
        }
    }
    out
}

pub(super) fn wireframe(
    class: &[u8],
    range: f64,
    angle: f64,
    face: u8,
    size: [f32; 3],
    mut emit: impl FnMut(Cylinder),
) {
    let ring = |frame, radius| Cylinder {
        frame,
        height: THICKNESS,
        radius,
        inner: Some(radius - THICKNESS),
    };
    let zero = [0.; 3];
    if class == b"PointLight" {
        for rotation in [[0., FRAC_PI_2, 0.], [FRAC_PI_2, 0., 0.], zero] {
            emit(ring(frame(2, zero, rotation), range));
        }
        return;
    }
    let half = angle.to_radians() * 0.5;
    let (sin, cos) = half.sin_cos();
    let (radius, depth) = (range * sin, range * cos);
    let rod = |p, rotation, height| Cylinder {
        frame: frame(face, p, rotation),
        height,
        radius: THICKNESS * 0.5,
        inner: None,
    };
    if class == b"SpotLight" {
        emit(ring(frame(face, [0., 0., depth], zero), radius));
        for sign in [1., -1.] {
            let at = sign * radius * 0.5;
            emit(rod([at, 0., depth * 0.5], [0., sign * half, 0.], range));
            emit(rod([0., at, depth * 0.5], [-sign * half, 0., 0.], range));
        }
        emit(rod([0., 0., range * 0.5], zero, range));
        return;
    }

    // TrapezoidalPrismWireframe._setCFrameValues. Only the surface prism
    // starts on the part face. Its center ray spans the full Range.
    let mut extents = zero;
    for (n, v) in axes(face).into_iter().zip(size) {
        extents[n.unsigned_abs() as usize - 1] = v as f64 * 0.5;
    }
    let [x, y, z] = extents;
    for (spread, plane) in [(0., z), (radius, z + depth)] {
        let (w, h) = (x + spread, y + spread);
        for sign in [1., -1.] {
            emit(rod([0., sign * h, plane], [0., FRAC_PI_2, 0.], 2. * w));
            emit(rod([sign * w, 0., plane], [FRAC_PI_2, 0., 0.], 2. * h));
        }
    }
    let tilt = (SQRT_2 * sin / cos).atan();
    let length = (2. * radius * radius + depth * depth).sqrt();
    for sx in [1., -1.] {
        for sy in [1., -1.] {
            emit(rod(
                [
                    sx * (x + radius * 0.5),
                    sy * (y + radius * 0.5),
                    z + depth * 0.5,
                ],
                [-sy * tilt, 0., -sx * sy * FRAC_PI_4],
                length,
            ));
        }
    }
    emit(rod([0., 0., z + range * 0.5], zero, range));
}
