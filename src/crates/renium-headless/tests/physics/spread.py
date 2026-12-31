"""python spread.py FOLDER RUN [RUN ...]: recordings of `Suite.spread` (a place made with --times), side against side.

With frames of any length no two runs agree, not even of the same engine, so each stage was built and let go many times and a side is the
spread of where its bodies were. For each stage the two spreads are compared by their energy distance over all bodies and moments, with the
chance (p) that two samples of one spread are that far apart, from 10,000 random divisions of the same samples. RUN is SIDE-NUMBER."""
import collections, json, sys
from pathlib import Path
import numpy as np
from compare import buf, side
W, G, DIVISIONS = 18, 196.2, 10000


class Runs:
    def __init__(self, folder, names):
        self.rows, self.pace, self.turns, self.speed = [], [], [], []
        for n in names:
            d = json.loads((Path(folder) / f"{n}.json").read_text("utf8")); self.stages, self.times = [s[1] for s in d["stages"]], d["times"]; of = [b[0] for b in d["bodies"]]; self.of, self.errors = np.array(of), d["errors"]
            r = buf(d["rows"], "<f4").reshape(-1, len(self.times), len(of) + len(d["probes"]), W)[:, :, :len(of)].astype(float); late = np.array(d["when"]).reshape(-1, len(self.times)) - np.array(self.times)
            r[..., :3] -= r[..., 12:15] * late[..., None, None]  # the frame comes a little after the moment
            self.rows.append(r); self.turns.append(len(r)); self.speed.append(round(d["ran"][0] / d["ran"][1], 4)); self.pace.append(buf(d["pace"], "<f4").reshape(-1, 3).astype(float))
        self.rows, self.pace = np.concatenate(self.rows), np.concatenate(self.pace)


def chance(a, b, rng):
    """The p of the energy distance between the samples a and b, each (samples, moments, numbers)."""
    x = np.concatenate([a, b]); n, m = len(a), len(b); d = np.zeros((n + m, n + m))
    for t in range(x.shape[1]):
        y = x[:, t]; e = np.sqrt(((y[:, None] - y[None]) ** 2).sum(-1)); s = e.mean()
        if s > 1e-9: d += e / s
    pick = np.zeros((DIVISIONS + 1, n + m)); pick[0, :n] = 1
    for i in range(1, DIVISIONS + 1): pick[i, rng.permutation(n + m)[:n]] = 1
    o = 1 - pick; aa, bb, ab = ((pick @ d) * pick).sum(1), ((o @ d) * o).sum(1), ((pick @ d) * o).sum(1); e = 2 * ab / (n * m) - aa / n ** 2 - bb / m ** 2
    return float((e[1:] >= e[0] - 1e-12).sum() + 1) / (DIVISIONS + 1) if e[0] > 1e-12 else 1.


def main(folder, names):
    groups = collections.OrderedDict(); [groups.setdefault(side(n), []).append(n) for n in names]; sides = {k: Runs(folder, v) for k, v in groups.items()}; first = next(iter(sides)); rng = np.random.default_rng(1)
    for k, r in sides.items():
        d, y, v = r.pace[5:].T; T = -v / G; ok = T > 1e-5; h = 2 * -y[ok] / (G * T[ok]) - T[ok]; q = lambda x: " ".join(f"{a:.4g}" for a in np.percentile(x, [1, 50, 99]))
        print(f"{k}: {r.turns} turns, simulated / real {r.speed}, errors {r.errors}; frame ms {q(d * 1000)}; steps a frame {dict(collections.Counter(np.round(T[ok] / h).astype(int).tolist()).most_common(5))}; length of a step, 1/s {dict(collections.Counter(np.round(1 / h, -1).astype(int).tolist()).most_common(5))}")
    a = sides[first]
    for k in list(sides)[1:]:
        b = sides[k]; out = []
        for i, s in enumerate(a.stages, 1):
            m, n = np.flatnonzero(a.of == i), np.flatnonzero(b.of == b.stages.index(s) + 1)
            if not len(m): continue
            x, y = (r.rows[:, :, z][..., [0, 1, 2, 3, 6, 9, 4, 7, 10]] for r, z in ((a, m), (b, n))); far = np.linalg.norm(np.median(x[..., :3], 0) - np.median(y[..., :3], 0), axis=-1); wide = np.median(np.linalg.norm(x[..., :3] - np.median(x[..., :3], 0), axis=-1), 0); at = np.unravel_index(far.argmax(), far.shape)
            out.append((chance(x.reshape(len(x), x.shape[1], -1), y.reshape(len(y), y.shape[1], -1), rng), s, far.max(), wide[at], a.times[at[0]]))
        out.sort(); bad = [x for j, x in enumerate(out) if x[0] <= .05 / len(out)]
        print(f"\n{first} / {k}: {len(bad)} of {len(out)} stages differ (p at most {.05 / len(out):.2g}); the 12 least alike:")
        for p, s, far, wide, t in out[:max(12, len(bad))]: print(f"  p {p:.4f}  {s[:40]:42} middles {far:.3g} studs apart after {t:g} s, where {first} itself spreads {wide:.3g}")


if __name__ == "__main__": main(sys.argv[1], sys.argv[2:])
