//! SculptOperation walks the connected surface around the brush hit. Read the
//! original neighborhood once so writes during a step cannot affect its slope.
use super::*;
use std::array::from_fn;

type Point = [i32; 3];

pub(super) struct Sculpt {
    pub grow: bool,
    pub auto: bool,
    pub centered: bool,
    pub ignore_water: bool,
    pub round: bool,
    pub offset: [f64; 3],
    pub strength: f64,
    pub size: f64,
}

fn row(s: S, table: i32, [x, y, _]: Point) -> i32 {
    get(s, get(s, table, x), y)
}

impl Sculpt {
    pub(super) fn apply(self, s: S, start: [f64; 3]) -> Option<[f64; 3]> {
        let len = |t| unsafe { (api().objlen)(s.0, t) };
        let dims = [len(3), len(get(s, 3, 1)), len(get(s, get(s, 3, 1), 1))];
        s.truncate(10);
        let [nx, ny, nz] = dims;
        let inside = |p: Point| (0..3).all(|i| (1..=dims[i]).contains(&p[i]));
        let index = |[x, y, z]: Point| (((x - 1) * ny + y - 1) * nz + z - 1) as usize;
        let mut cells = Vec::with_capacity(index(dims) + 1);
        let air = material(s, 9);
        let water = material(s, 10);
        for x in 1..=nx {
            for y in 1..=ny {
                let materials = row(s, 3, [x, y, 1]);
                let occupancies = row(s, 4, [x, y, 1]);
                for z in 1..=nz {
                    let mat = material(s, get(s, materials, z));
                    let occ = s.number(get(s, occupancies, z));
                    cells.push(if self.ignore_water && mat == water {
                        (0., air)
                    } else {
                        (occ, mat)
                    });
                    s.truncate(occupancies);
                }
                s.truncate(10);
            }
        }
        let radius = f64::from(nx) * 2.;
        // SculptOperation uses the closest cell changed in the previous
        // sample only while that cell is still inside the half-density contour.
        let track = !self.centered && start.iter().map(|n| n * n).sum::<f64>().sqrt() < radius - 2.;
        let center = from_fn(|i| {
            ((2. - self.offset[i] + if track { start[i] } else { 0. }) / 4.).round() as i32
        });
        let mut closest = self.size * 4.;
        let mut next_start = None;
        let around = |[x, y, z]: Point| {
            (x - 1..=x + 1)
                .flat_map(move |a| {
                    (y - 1..=y + 1).flat_map(move |b| (z - 1..=z + 1).map(move |c| [a, b, c]))
                })
                .filter(move |&p| inside(p))
        };
        let mut stack: Vec<_> = around(center).collect();
        let mut seen = vec![false; cells.len()];
        for &p in &stack {
            seen[index(p)] = true;
        }
        let empty = stack.iter().any(|&p| cells[index(p)].0 == 0.);
        let full = stack.iter().any(|&p| cells[index(p)].0 == 1.);
        let mut surface = self.centered
            || (empty && full)
            || stack.iter().any(|&p| {
                let occ = cells[index(p)].0;
                occ > 0. && occ < 1.
            });
        let power =
            (self.strength + 0.08) * (self.size.ln() / if self.grow { 28. } else { 14. } + 0.025);
        while let Some(p) = stack.pop() {
            let (old, mat) = cells[index(p)];
            if !surface && ((empty && old != 0.) || (full && old != 1.)) {
                surface = true;
                seen.fill(false);
            }
            let mut sum = 6.;
            let mut count = 0;
            let mut edge = false;
            let mut auto = None;
            let mut all_empty = true;
            let mut all_full = true;
            for q in around(p).filter(|&q| q != p) {
                let (v, m) = cells[index(q)];
                all_empty &= v == 0.;
                all_full &= v == 1.;
                if m != air {
                    auto = Some(q);
                }
                if (0..3).filter(|&i| p[i] != q[i]).count() == 1
                    && (!self.grow || (0..3).all(|i| q[i] < dims[i]))
                {
                    count += 1;
                    sum += if self.grow { v } else { -v };
                    edge |= v == if self.grow { 1. } else { 0. };
                }
            }
            let skip = if self.grow {
                all_full || (old == 0. && all_empty)
            } else {
                all_empty || (old == 1. && all_full)
            };
            if !surface || !skip {
                for q in around(p) {
                    if q == p || seen[index(q)] {
                        continue;
                    }
                    let v = cells[index(q)].0;
                    let follow = if self.grow {
                        v < 1. && (old != 0. || v != 0.)
                    } else {
                        v > 0. && (old != 1. || v != 1.)
                    };
                    if !surface || follow {
                        seen[index(q)] = true;
                        stack.push(q);
                    }
                }
            }
            if !surface
                || (self.grow && count == 0)
                || old == if self.grow { 1. } else { 0. }
                || (!edge && old == if self.grow { 0. } else { 1. })
            {
                continue;
            }
            let delta: [f64; 3] = from_fn(|i| self.offset[i] + 4. * f64::from(p[i] - 1));
            let distance = delta.iter().map(|x| x * x).sum::<f64>().sqrt();
            let d = if self.round { distance } else { 0. };
            let coverage = if self.round {
                ((radius - d) / 4.).clamp(0., 1.)
            } else {
                1.
            };
            if if self.grow {
                coverage < 0.5
            } else {
                coverage <= 0.5
            } {
                continue;
            }
            let weight = power * coverage * (std::f64::consts::FRAC_PI_2 * d / radius).cos();
            let next = if self.grow {
                (old + sum / f64::from(count) * weight).min(1.)
            } else {
                old - sum / 6. * weight
            };
            if !self.centered && next != old && distance < closest {
                closest = distance;
                next_start = Some(delta);
            }
            if next <= 1. / 256. && !self.grow {
                set(s, row(s, 5, p), p[2], 9);
                set_number(s, row(s, 6, p), p[2], 0.);
            } else if next != old {
                if self.grow && mat == air {
                    let m = if self.auto {
                        auto.map_or(9, |q| get(s, row(s, 3, q), q[2]))
                    } else {
                        7
                    };
                    set(s, row(s, 5, p), p[2], m);
                }
                set_number(s, row(s, 6, p), p[2], next);
            }
            s.truncate(10);
        }
        next_start
    }
}
