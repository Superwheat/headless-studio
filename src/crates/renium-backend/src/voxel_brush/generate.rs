//! Native port of GenerateOperation and Util/Generation. Use the edit VM's
//! math.noise and seeded RNG for the same primitive samples as the host.
use super::*;
#[path = "biomes.rs"]
mod biomes;
use biomes::{Material, SURFACE, Sample, WATER};

type Point = [f64; 3];

struct Generator<'a> {
    vm: S,
    seed: f64,
    randoms: &'a [f64; 999],
    biomes: Vec<String>,
    rotation: [[f32; 3]; 3],
    size: f64,
    blend: f64,
    caves: bool,
    map_height: f64,
}

fn threshold(value: f64, cutoff: f64, width: f64) -> f64 {
    if width == 0. {
        f64::from(value > cutoff)
    } else {
        ((value - cutoff) / width).clamp(0., 1.)
    }
}

impl Generator<'_> {
    fn noise(&self, point: Point, k: i32, scale: f64) -> f64 {
        // Perlin receives a Vector3, then divides its components as Luau numbers.
        let [x, y, z] = point.map(|v| f64::from(v as f32));
        let s = self.vm;
        s.dup(4);
        s.num(x / scale + f64::from(k) * 17. + self.seed);
        s.num(y / scale - self.seed);
        s.num(z / scale - f64::from(k * k));
        unsafe { (api().call)(s.0, 3, 1) };
        let value = s.number(s.top());
        s.pop(1);
        value
    }

    fn random(&self, x: f64, y: f64, z: f64) -> f64 {
        let k = self.seed;
        let v = x + y + z + 7. + k + (k - x) * (z + 7.) + (7. - y) * (k + z);
        let mut i = (v % 999.).floor();
        if v < 0. {
            i = (i + 998.).clamp(0., 998.);
        }
        self.randoms[i as usize]
    }

    // Nine jittered sites around the warped column. Accumulate repeated
    // biomes before normalizing the distance weights.
    fn weights(&self, x: f64, z: f64) -> ([(usize, f64); 9], usize) {
        let mut weights = [0.; 9];
        if self.biomes.len() == 1 {
            return ([(0, 1.); 9], 1);
        }
        let warp = |v: f64, k| {
            v / self.size
                + 0.25 * (self.noise([x, 0., z], k, self.size * 0.3) * 0.5 + 0.5)
                + 0.075 * (self.noise([x, 0., z], k + 2, self.size * 0.05) * 0.5 + 0.5)
        };
        let (u, v) = (warp(x, 233), warp(z, 234));
        let sites: [(f64, usize); 9] = std::array::from_fn(|i| {
            // GenerateOperation stores sites in (x + 1) + 3 * (z + 1) order.
            let a = (u + ((i % 3) as f64 - 1.) + 0.5).floor();
            let b = (v + ((i / 3) as f64 - 1.) + 0.5).floor();
            let dx = a + (self.random(a, b, 53.) - 0.5) * 0.75 - u;
            let dz = b + (self.random(a, b, 73.) - 0.5) * 0.75 - v;
            let index = ((1. - self.random(a, b, 0.)) * self.biomes.len() as f64).ceil() as usize;
            (dx * dx + dz * dz, index.saturating_sub(1))
        });
        let nearest = sites.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let mut total = 0.;
        let mut active = [(0, 0.); 9];
        let mut count = 0;
        for (d, i) in sites {
            let w = if d == nearest {
                1.
            } else if self.blend == 0. {
                0.
            } else {
                ((nearest.sqrt() / d.sqrt() - (1. - self.blend)) / self.blend)
                    .max(0.)
                    .powf(2.1)
            };
            if w > 0. && weights[i] == 0. {
                active[count].0 = i;
                count += 1;
            }
            weights[i] += w;
            total += w;
        }
        // ProcessVoxel walks WeightPoints twice. Keep the VM's hash order for
        // rounding and tied surfaces, once per mixed column, never per voxel.
        if count > 1 {
            let s = self.vm;
            unsafe { (api().createtable)(s.0, self.biomes.len() as c_int, 0) };
            let table = s.top();
            for &(i, _) in &active[..count] {
                s.str(&self.biomes[i]);
                s.num(i as f64);
                unsafe { (api().rawset)(s.0, table) };
            }
            unsafe { (api().pushnil)(s.0) };
            count = 0;
            while unsafe { (api().next)(s.0, table) } != 0 {
                let i = s.number(s.top()) as usize;
                active[count] = (i, weights[i] / total);
                count += 1;
                s.pop(1);
            }
            s.pop(1);
        } else {
            active[0].1 = 1.;
        }
        (active, count)
    }

    fn mix(&self, point: Point, depth: f64, weights: &[(usize, f64)]) -> Sample {
        if self.biomes.len() == 1 {
            return self.biome(&self.biomes[0], point, depth);
        }
        let mut samples = [(0., c"Grass", c"Rock"); 9];
        let mut mean = 0.;
        for &(i, w) in weights {
            samples[i] = self.biome(&self.biomes[i], point, depth);
            mean += samples[i].0 * w;
        }
        let mut best = (0., c"CrackedLava", c"Rock");
        for &(i, w) in weights {
            let b = &self.biomes[i];
            let (v, surface, fill) = samples[i];
            let height = match b.as_str() {
                "Arctic" => {
                    if w > 0.2 {
                        v
                    } else {
                        0.
                    }
                }
                "Canyons" => {
                    if w > 0.7 {
                        v
                    } else {
                        0.
                    }
                }
                _ => {
                    let weight = if b == "Mountains" { w.powi(3) } else { w };
                    mean * (1. - weight) + v * weight
                }
            };
            if height > best.0 {
                best = (height, surface, fill);
            }
        }
        best
    }

    fn voxel(&self, p: Point, height: f64, weights: &[(usize, f64)]) -> (Material, f64, bool) {
        let [x, y, z] = p;
        if y == 1. {
            return (c"CrackedLava", 1., false);
        }
        let depth = 1. - (y - 1.) / (height - 1.);
        let level = 1. - depth;
        let (value, surface, fill) = if !(0.1..=0.65).contains(&depth) {
            (0.5, c"CrackedLava", c"Rock")
        } else {
            self.mix(
                p,
                depth * 0.9 + (self.noise(p, 107, 15.) * 0.5 + 0.5) * 0.1,
                weights,
            )
        };
        let density = (depth + value) * 0.5;
        let top = density > 0.5 - SURFACE && density < 0.5 + SURFACE;
        let arctic = weights.iter().any(|&(i, _)| self.biomes[i] == "Arctic");
        let mut caves = 0.;
        if self.caves
            && (!arctic || depth > 0.65)
            && (!top || (WATER + 0.005..=WATER + 0.58).contains(&level))
        {
            caves = (4..=6)
                .map(|k| {
                    let n = self.noise(p, k, 30.) * 0.5 + 0.5;
                    threshold(if n < 0.5 { n * 2. } else { 2. - n * 2. }, 0.84, 0.01)
                })
                .product();
            if top {
                caves = (caves - threshold(self.noise([x, 0., z], 143, 62.) * 0.5 + 0.5, 0.35, 0.))
                    .max(0.);
            }
        }
        let occ = threshold(density - caves, 0.5, self.map_height);
        if level < WATER && density <= 0.5 && occ <= 0. {
            return (c"Water", 1., false);
        }
        let mat = if occ <= 0. {
            c"Air"
        } else if top {
            surface
        } else {
            fill
        };
        (mat, occ, top && (occ <= 0. || mat == c"Air"))
    }
}

pub(in crate::luau) unsafe extern "C-unwind" fn apply(l: L) -> c_int {
    let s = S(l);
    let list = s.field(1, c"biomes");
    let len = |t| unsafe { (api().objlen)(l, t) };
    let biomes = (1..=len(list))
        .filter_map(|i| s.text(get(s, list, i)))
        .collect::<Vec<_>>();
    s.truncate(7);
    let seed = s
        .text(s.field(1, c"seed"))
        .unwrap_or_default()
        .bytes()
        .fold(0u32, |seed, ch| {
            let v = if ch.is_ascii_digit() {
                (seed + 6) * (u32::from(ch - b'0') + 5)
            } else {
                (seed + 7) * (u32::from(ch) + 3)
            };
            v % 61803
        });
    let numbers: [f64; 999] = std::array::from_fn(|i| {
        let v = s.number(get(s, 6, i as i32 + 1));
        s.pop(1);
        v
    });
    let mut rotation = [[0.; 3]; 3];
    if biomes.iter().any(|b| b == "Lavascape") {
        let matrix = s.field(1, c"rotation");
        for (i, v) in rotation.iter_mut().flatten().enumerate() {
            *v = s.number(get(s, matrix, 4 + i as c_int)) as f32;
            s.pop(1);
        }
        s.pop(1);
    }
    let generator = Generator {
        vm: s,
        rotation,
        seed: f64::from(seed),
        randoms: &numbers,
        biomes,
        size: s.number(s.field(1, c"size")),
        blend: s.number(s.field(1, c"blend")),
        caves: unsafe { (api().toboolean)(l, s.field(1, c"caves")) != 0 },
        map_height: s.number(s.field(1, c"height")),
    };
    let x = s.number(get(s, 7, 1));
    let z = s.number(get(s, 7, 3));
    s.truncate(7);
    let mats = get(s, 2, 1);
    let occs = get(s, 3, 1);
    let height = len(mats);
    let width = len(get(s, mats, 1));
    s.pop(1);
    for j in 1..=width {
        let z = z + f64::from(j - 1);
        let (weights, count) = generator.weights(x, z);
        let mut done = false;
        for y in 1..=height {
            let (material, density, finish) = if done {
                (c"Air", 0., true)
            } else {
                generator.voxel([x, f64::from(y), z], f64::from(height), &weights[..count])
            };
            done = finish;
            set(s, get(s, mats, y), j, s.field(5, material));
            set_number(s, get(s, occs, y), j, density);
            s.truncate(occs);
        }
    }
    0
}
