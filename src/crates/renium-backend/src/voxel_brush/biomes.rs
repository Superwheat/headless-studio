//! TerrainEditor/Src/Util/BiomeGenerators. Generator inputs are in voxel
//! coordinates. Height, surface and fill are mixed separately by ProcessVoxel.
use super::{Generator, Point, threshold};

pub(super) type Material = &'static std::ffi::CStr;
pub(super) type Sample = (f64, Material, Material);
pub(super) const WATER: f64 = 0.48;
pub(super) const SURFACE: f64 = 0.018;

impl Generator<'_> {
    pub(super) fn biome(&self, name: &str, p: Point, depth: f64) -> Sample {
        let [x, y, z] = p;
        let flat = [x, 0., z];
        let h = 1. - depth;
        let n = |p, k, scale| self.noise(p, k, scale);
        let f = |p, k, scale| n(p, k, scale) * 0.5 + 0.5;
        let ridge = |p, k, scale| 1. - n(p, k, scale).abs();
        match name {
            "Water" => (
                0.36 + f(p, 2, 50.) * 0.08,
                if h < 0.44 { c"Slate" } else { c"Sand" },
                c"Rock",
            ),
            "Dunes" => {
                let d = f(flat, 227, 20.) * 24.;
                let v = ridge(flat, 201, 40.) + ridge([x / 10. + d, 0., z + d], 200, 48.);
                (0.4 + 0.1 * v, c"Sand", c"Sandstone")
            }
            "Hills" => {
                let q = [f(p, 17, 20.) * 20., 0., z + f(p, 19, 20.) * 20.];
                let r = n(q, 2, 200.).abs().sqrt();
                let a = f(p, 3, 60.);
                let v = 0.48 + a * 0.05 + (0.05 + a * 0.1 + f(p, 4, 25.) * 0.125) * r;
                let shore = h * 0.9 + r * 0.1;
                (
                    v,
                    if shore < WATER - 0.015 {
                        c"Mud"
                    } else if shore < WATER {
                        c"Ground"
                    } else {
                        c"Grass"
                    },
                    c"Slate",
                )
            }
            "Mountains" => {
                let q = [x + f(p, 17, 20.) * 20., 0., z + f(p, 19, 20.) * 20.];
                let mut total = 0.;
                let mut weight = 0.;
                for i in 1..=8 {
                    let scale = 0.65f64.powi(i - 1);
                    total += scale * ridge([x, y / 20., z], 100 + i, (1. / f64::from(i)) * 160.);
                    weight += scale;
                }
                let v = -0.4 + 1.2 * (total / weight) + n(q, 2, 200.).abs() * 0.2;
                let mat = if depth < 0.275 {
                    c"Snow"
                } else if depth < 0.35 {
                    c"Rock"
                } else if depth < 0.4 {
                    c"Ground"
                } else if h < WATER {
                    c"Rock"
                } else if h < WATER + 0.01 {
                    c"Mud"
                } else if h < WATER + 0.015 {
                    c"Ground"
                } else {
                    c"Grass"
                };
                (v, mat, c"Rock")
            }
            "Plains" => {
                let q = [x + f(p, 17, 40.) * 25., 0., z + f(p, 19, 40.) * 25.];
                let r = n(q, 2, 200.).abs();
                let dry = threshold(r, 0.01, 0.);
                let rocks = threshold(n(flat, 101, 7.).abs(), 0.3, 0.7)
                    * threshold(f(flat, 102, 50.), 0.6, 0.05);
                let v = 0.5 + f(p, 2, 100.) * 0.02 + r * 0.05 + rocks * 0.05 + dry * 0.005;
                let on_surface = (v - (y - 1.) / (self.map_height - 1.)).abs() < SURFACE * 0.8;
                let mat = if rocks > 0. {
                    c"Rock"
                } else if !on_surface {
                    c"Mud"
                } else if dry <= 0. {
                    c"Water"
                } else if h < WATER - 0.01 {
                    c"Sand"
                } else {
                    c"Grass"
                };
                (v, mat, if rocks > 0. { c"Rock" } else { c"Sandstone" })
            }
            "Marsh" => {
                let offset = |k| n(flat, k, 7.) * 10. + n(flat, k + 1, 30.) * 50.;
                let r = f([x + offset(5), 0., z + offset(9)], 2, 70.);
                let island = threshold(r, 0.65, 0.);
                let v = WATER - 0.04
                    + r * island * 0.025
                    + f(p, 4, 100.) * 0.035
                    + f(p, 3, 20.) * 0.025;
                let mat = if island >= 1. {
                    c"Grass"
                } else if h < WATER - 0.01 {
                    c"Mud"
                } else if h < WATER + 0.01 {
                    c"Ground"
                } else {
                    c"Grass"
                };
                (v, mat, c"Slate")
            }
            "Arctic" => {
                let q = [x + n(flat, 5, 8.) * 5., y / 8., z + n(flat, 9, 8.) * 5.];
                let r = ridge(q, 2, 20.);
                let ice = f([x, y / 4., z], 436, 2.);
                let cut = threshold(r, 0.8, 0.1);
                let slope = f(flat, 6, 74.) - 0.5;
                let crack = if slope < 0. {
                    if r > 1. + slope * 0.5 { -0.17 } else { 0. }
                } else {
                    cut * 0.1 * ice * slope
                };
                let v = 0.55 + r * 0.05 * slope + crack + f(flat, 123, 25.) * 0.025;
                let glacier = h < WATER - 0.1 || (cut > 0.6 && slope > 0.1 && ice > 0.5);
                (v, if glacier { c"Glacier" } else { c"Snow" }, c"Glacier")
            }
            "Canyons" => {
                let a = n(flat, 2, 200.).abs();
                let q = [x + n(flat, 5, 20.) * 20., 0., z + n(flat, 9, 20.) * 20.];
                let b = n(q, 2, 200.).abs();
                let t = |v, d| threshold(b, v, d);
                let base = t(0., 0.05);
                let v = 0.42
                    + f(p, 2, 70.) * 0.05
                    + a * 0.05
                    + base * 0.04
                    + t(0.05, 0.) * 0.08
                    + t(0.05, 0.075) * 0.04
                    + t(0.125, 0.) * 0.01
                    + t(0.0575, 0.2725) * 0.01
                    + threshold(a, 0.33, 0.12) * 0.06
                    + t(0.45, 0.) * 0.14
                    + t(0.45, 0.04) * 0.025
                    + t(0.49, 0.) * 0.02;
                let sand = h < WATER + 0.015 || (base > 0. && base < 1.);
                let fill = match ((1. - self.random(1., y, 2.)) * 10.).ceil() as i32 {
                    1 => c"Rock",
                    2 => c"Mud",
                    3 | 4 => c"Sand",
                    _ => c"Sandstone",
                };
                (v, if sand { c"Sand" } else { c"Sandstone" }, fill)
            }
            "Lavascape" => {
                let d = |k| n([x, y * 0.25, z], k, 8.) * 5.;
                let q = [x + d(21), y + d(22), z + d(23)];
                let a = ridge(
                    [q[0] + n(p, 22, 30.) * 30., q[1], q[2] + n(p, 24, 30.) * 30.],
                    2,
                    120.,
                );
                let b = ridge(q, 3, 40.) * (a * 0.25 + 0.75);
                let c = ridge(q, 4, 20.) * (b * 0.25 + 0.75);
                let lava = (1.
                    - threshold(a, 0.975, 0.)
                    - threshold(b, 0.925, 0.)
                    - threshold(c, 0.9, 0.))
                .max(0.);
                let rock = threshold(f(p, 9, 40.), 0.25, 0.5) * f(p, 10, 60.);
                // CFrame * Vector3 and component-wise division both round to f32.
                let [x, y, z] = q.map(|v| v as f32);
                let rotated = self.rotation.map(|[a, b, c]| a * x + b * y + c * z);
                let r = std::array::from_fn(|i| f64::from(rotated[i] / [40., 300., 30.][i]));
                let pillar = threshold(f(r, 123, 1.), 0.6, 0.4);
                let v = WATER
                    + 0.02
                    + lava * (0.5 + rock * 0.5) * 0.02
                    + rock * 0.05
                    + pillar * 0.3
                    + if h > WATER + 0.01 || pillar > 0. {
                        0.04
                    } else {
                        0.
                    };
                let mat = if pillar > 0. {
                    c"Rock"
                } else if lava < 1. {
                    c"CrackedLava"
                } else {
                    c"Basalt"
                };
                (
                    v,
                    if mat == c"CrackedLava" && h < WATER {
                        c"Basalt"
                    } else {
                        mat
                    },
                    mat,
                )
            }
            _ => (0.5, c"Grass", c"Rock"),
        }
    }
}
