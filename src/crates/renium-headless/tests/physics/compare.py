"""python compare.py FOLDER A B [C ...] [--slipped]: recordings of the suite against each other, stage by stage.

Runs are named SIDE-NUMBER; every pair is compared at the physics steps both have. A stage is `exact to N (P)` when in all P pairs every
body, probe and read-out has the same bits at every common step up to step N. A run counts only up to its first late frame (see `clean`),
unless --slipped is given. Characters follow the frame and not the step, so they differ between any two runs whose frames were cut in
another way: read a side against itself before one side against the other."""
import base64, collections, itertools, json, os, subprocess, sys
from pathlib import Path
import numpy as np
W, slipped = 18, False
FEW = 20  # fewer common steps than this prove nothing


def buf(v, kind):
    raw = base64.b64decode(v.get("zbase64") or v.get("base64") or "")
    if "zbase64" in v: raw = subprocess.run(["zstd", "-dcq"], input=raw, stdout=subprocess.PIPE, check=True, creationflags=0x08000000 if os.name == "nt" else 0).stdout
    return np.frombuffer(raw, kind)


class Run:
    def __init__(self, path):
        d = json.loads(Path(path).read_text("utf8")); self.d, self.name = d, Path(path).stem
        self.who = [tuple(b) for b in d["bodies"]] + [tuple(b) for b in d["probes"]]; self.n = len(self.who)
        self.stages = [tuple(s) for s in d["stages"]]; self.of = np.array([b[0] for b in self.who])
        self.meta = buf(d["meta"], "<f8").reshape(-1, 10); self.steps = np.round(self.meta[:, 0]).astype(int); self.exact_steps = np.abs(self.meta[:, 0] - self.steps).max() if len(self.steps) else 0
        self.hash = buf(d["hashes"], "<u4").reshape(-1, self.n); rows = buf(d["rows"], "<f4").reshape(-1, self.n, W); self.rows = {int(self.steps[k]): r for k, r in zip(d["at"], rows)}
        # an overrun frame skips steps of the bodies while the game's clock goes on. That shifts the rhythm of the work the engine does every
        # fourth step, so from there on two runs are no longer the same experiment; the recording counts up to the first such slip
        ahead = np.round(self.meta[:, 7] * 240 - self.meta[:, 0]).astype(int); late = np.flatnonzero(ahead != ahead[0]); self.phase, self.clean = int(ahead[0]) % 240, int(self.steps[late[0] - 1]) if len(late) else int(self.steps[-1])
        self.at = {}
        for k, s in enumerate(self.steps):
            if s <= self.clean or slipped: self.at.setdefault(int(s), k)


def pair(a, b):
    """For each stage both have: common steps, first step with other bits, and the largest distance between the same bodies."""
    both = sorted(a.at.keys() & b.at.keys()); ia, ib = [a.at[s] for s in both], [b.at[s] for s in both]
    full = sorted(a.rows.keys() & b.rows.keys() & set(both)); out = {}
    for i, s in enumerate(a.stages, 1):
        if s not in b.stages: continue
        m, n = np.flatnonzero(a.of == i), np.flatnonzero(b.of == b.stages.index(s) + 1)
        if not len(m): continue
        assert [a.who[k][1] for k in m] == [b.who[k][1] for k in n], f"{a.name} and {b.name} did not build the same bodies in {s[1]}"
        d = (a.hash[ia][:, m] != b.hash[ib][:, n]).any(1); far = max((np.nanmax(np.linalg.norm(a.rows[q][m, :3].astype(float) - b.rows[q][n, :3], axis=1)) for q in full), default=0)
        out[s[1]] = (int(d.sum()), both[int(d.argmax())] if d.any() else None, float(far), len(both), both[-1] if both else 0)
    return len(both), out


def side(name): return name.rsplit("-", 1)[0]


def main(folder, names):
    runs = [Run(Path(folder) / f"{n}.json") for n in names]
    for r in runs: print(f"{r.name:24} {len(r.stages)} stages, {r.n} bodies, {len(r.steps)} samples, steps {r.steps[0]} to {r.steps[-1]}, released at {r.phase} of 240, no slip up to {r.clean}, errors {r.d['errors']}, steps per sample {dict(sorted(collections.Counter(np.diff(r.steps).tolist()).items()))}")
    table = collections.defaultdict(dict); common = {}
    for a, b in itertools.combinations(runs, 2): common[a.name, b.name], got = pair(a, b); [table[s].__setitem__((a.name, b.name), v) for s, v in got.items()]
    kinds = sorted({tuple(sorted((side(a), side(b)))) for a, b in common})
    print("common steps", {" / ".join(k): v for k, v in common.items()})
    print("stage".ljust(44), *(" / ".join(k).ljust(34) for k in kinds))
    for s, v in table.items():
        cells = []
        for k in kinds:
            ps = [x for (a, b), x in v.items() if tuple(sorted((side(a), side(b)))) == k and x[3] >= FEW]; bad = [x for x in ps if x[0]]
            cells.append(("too few common steps" if not ps else f"exact to {min(x[4] for x in ps)} ({len(ps)})" if not bad else f"{len(bad)} of {len(ps)} differ, step {min(x[1] for x in bad)}, {max(x[2] for x in ps):.3g}").ljust(34))
        print(s.ljust(44), *cells)
    first = runs[0]
    for r in runs[1:]:
        mine, theirs = ({} for _ in "ab")
        for r_, to in ((first, mine), (r, theirs)):
            for w, x in zip(r_.who, r_.d["statics"]):
                if w[0]: to.setdefault(r_.stages[w[0] - 1][1], []).append((w[1], x))
        bad = [(s, a[0]) for s in mine.keys() & theirs.keys() for a, b in zip(mine[s], theirs[s]) if a != b]
        print(f"mass, centre, inertia, material of {first.name} / {r.name}:", "all equal" if not bad else f"{len(bad)} differ: {sorted(bad)[:6]}")


if __name__ == "__main__":
    slipped = "--slipped" in sys.argv; main(sys.argv[1], [a for a in sys.argv[2:] if a != "--slipped"])
