"""python net.py FOLDER RUN [RUN ...]: tests with a server and two clients, side against side.

RUN is SIDE-NUMBER; its recordings are RUN-s.json, RUN-1.json and RUN-2.json (server, client 1, client 2), all on one clock. Messages between
processes never arrive at the same moment twice, so nothing here is compared bit for bit: every 15-second cycle gives one value of each
measure, and a side is the spread of its values. `differs` marks a measure whose values are unlikely (p < 0.001) to come from one spread."""
import collections, json, math, sys
from pathlib import Path
import numpy as np
from compare import buf
HEAD, G = 18, 196.2
KEYS = ["dt", "beat", "y", "v", "fps", "data send", "data receive", "physics send", "physics receive", "game time", "ping", "awake"]


class Process:
    def __init__(self, path):
        d = json.loads(Path(path).read_text("utf8")); self.d, self.names, self.events = d, d["bodies"], d["events"]; n = len(self.names)
        raw = buf(d["rows"], "<f4").reshape(-1, HEAD + 8 * n); self.t = raw[:, :2].copy().view("<f8")[:, 0]; self.head = {k: raw[:, 2 + i].astype(float) for i, k in enumerate(KEYS)}
        b = raw[:, HEAD:].reshape(len(raw), n, 8); self.p, self.v, self.owner, self.age = b[:, :, :3].astype(float), b[:, :, 3:6].astype(float), b[:, :, 6], b[:, :, 7].astype(float)
    def of(self, name): return self.names.index(name)
    def track(self, name, times): i = self.of(name); return np.stack([np.interp(times, self.t, self.p[:, i, k]) for k in range(3)], 1)


def lag(source, view, name, a, b):
    """How many ms `view` is behind `source` between a and b, and how far apart (studs) they are on the way once that is taken out."""
    t = np.arange(a, b, 1 / 120); seen = view.track(name, t); best = min(((np.sqrt(((seen - source.track(name, t - d)) ** 2).sum(1).mean()), d) for d in np.arange(-.05, .5, .002)), key=lambda x: x[0]); return best[1] * 1000, best[0]


def measure(folder, run):
    S, A, B = (Process(Path(folder) / f"{run}-{w}.json") for w in "s12"); out = collections.defaultdict(list); one, two = S.names[:2]; cycle = S.d["cycle"]
    for c in range(int(round(S.t[-1] / cycle))):
        T = c * cycle
        for who, p in (("server", S), ("client", A), ("client", B)):
            k = (p.t >= T) & (p.t < T + cycle); h = {x: y[k] for x, y in p.head.items()}; d = np.diff(p.t[k]); sim = -h["v"] / G; ok = sim > 1e-4
            step = 2 * -h["y"][ok] / (G * sim[ok]) - sim[ok]; add = lambda n, v: out[f"{who}: {n}"].append(float(v))
            add("frames a second", len(d) / d.sum()); add("longest frame, ms", d.max() * 1000); add("simulated seconds a second", np.ptp(h["game time"]) / d.sum()); add("share of frames with steps of 1/240 s", (np.abs(1 / step - 240) < 12).mean()); add("steps a frame", (sim[ok] / step).mean())
            add("GetRealPhysicsFPS", np.median(h["fps"])); add("physics sent, KB/s", h["physics send"].mean()); add("physics received, KB/s", h["physics receive"].mean()); add("data sent, KB/s", h["data send"].mean()); add("data received, KB/s", h["data receive"].mean())
            if p is not S: add("ping, ms", np.median(h["ping"]) * 1000)
        for me, own, others in ((one, A, (("server", S), ("other client", B))), (two, B, (("server", S), ("other client", A)))):
            i = own.of(me); k = (own.t >= T + 1) & (own.t < T + 6); y = own.p[k, i]
            out["character: height of its jump"].append(y[:, 1].max() - np.median(y[:, 1])); out["character: way walked"].append(np.linalg.norm(np.diff(y[:, ::2], axis=0), axis=1).sum()); out["character: top speed"].append(np.linalg.norm(own.v[k, i][:, ::2], axis=1).max())
            for who, p in others: ms, far = lag(own, p, me, T + 1, T + 6); out[f"character seen by {who}: ms behind"].append(ms); out[f"character seen by {who}: studs off the way"].append(far)
        for name, a, b in (("Drop", 1.1, 3), ("Roll", 1.1, 5)):
            for p in (A, B):
                ms, far = lag(S, p, name, T + a, T + b); out[f"{name}, server's, seen by a client: ms behind"].append(ms); out[f"{name}, server's, seen by a client: studs off the way"].append(far)
                k = (p.t >= T + a) & (p.t < T + b); q = p.age[k, p.of(name)]; out[f"{name}: updates a second"].append((np.diff(q) < 0).sum() / (b - a))
        for name in S.names[2:]:
            i = S.of(name); k = (S.t >= T + 1.5) & (S.t < T + cycle - .2); o = S.owner[k, i]; out[f"{name}: owner changes"].append((np.diff(o) != 0).sum())
            for w in (0, 1, 2): out[f"{name}: share of time with {('the server', 'client 1', 'client 2')[w]}"].append((o == w).mean())
            rest = [p.track(name, np.array([T + cycle - .1]))[0] for p in (S, A, B)]; out[f"{name}: rests at x"].append(rest[0][0]); out[f"{name}: rests at z"].append(rest[0][2]); out[f"{name}: the three disagree at rest"].append(max(np.linalg.norm(x - rest[0]) for x in rest))
        i = S.of("Given"); k = (S.t >= T + 6) & (S.t < T + 9)
        for w, asked in ((1, 6), (2, 7), (0, 7.5)): got = S.t[k][S.owner[k, i] == w]; out[f"Given: ms until {('the server', 'client 1', 'client 2')[w]} has it"].append((got[got > T + asked - .01][0] - T - asked) * 1000 if (got > T + asked - .01).any() else math.nan)
        for who, p in (("server", S), ("client 1", A), ("client 2", B)):
            k = (p.t >= T + 6.4) & (p.t < T + 8.4); y = p.p[k, p.of("Given")]; out[f"Given: highest, seen by {who}"].append(y[:, 1].max()); out[f"Given: largest move in a frame, seen by {who}"].append(np.linalg.norm(np.diff(y, axis=0), axis=1).max())
            k = (p.t >= T + 8.6) & (p.t < T + 10.4); y = p.p[k, p.of("Thrown")]; low = np.flatnonzero(y[:, 1] < 1.8); out[f"Thrown: ms in the air, seen by {who}"].append((p.t[k][low[0]] - T - 8.5) * 1000 if len(low) else math.nan)
            if len(low): out[f"Thrown: lands at x, seen by {who}"].append(y[low[0], 0])
        k = (S.t >= T + 8.55) & (S.t < T + 12); o, t = S.owner[k, S.of("Thrown")], S.t[k]
        for w in (1, 2): got = t[o == w]; out[f"Thrown: ms until client {w} has it"].append((got[0] - T - 8.5) * 1000 if len(got) else math.nan)
        ms, far = lag(B, S, "Raft", T + 11, T + 13); out["Raft, client 2's, seen by server: ms behind"].append(ms); out["Raft, client 2's, seen by server: studs off the way"].append(far)
    return out


def unlikely(a, b):
    """Mann-Whitney, both ways, by its normal approximation."""
    a, b = [x for x in a if x == x], [x for x in b if x == x]
    if len(a) < 4 or len(b) < 4: return False
    both = np.array(a + b); order = np.unique(both, return_inverse=True, return_counts=True); top = np.cumsum(order[2]); rank = (top - (order[2] - 1) / 2)[order[1]]
    n, m = len(a), len(b); u = rank[:n].sum() - n * (n + 1) / 2; tie = (order[2] ** 3 - order[2]).sum(); s = math.sqrt(n * m / 12 * (n + m + 1 - tie / ((n + m) * (n + m - 1))))
    return s > 0 and math.erfc(abs(u - n * m / 2) / s / math.sqrt(2)) < .001


if __name__ == "__main__":
    sides = collections.OrderedDict()
    for r in sys.argv[2:]:
        for k, v in measure(sys.argv[1], r).items(): sides.setdefault(r.rsplit("-", 1)[0], collections.defaultdict(list))[k] += v
    first = next(iter(sides)); print("middle value, smallest to largest".ljust(52), *(f"{s} ({max(map(len, d.values()))})".ljust(30) for s, d in sides.items()))
    for k in sides[first]:
        cells = []
        for s, d in sides.items(): v = [x for x in d[k] if x == x]; cells.append((f"{np.median(v):.4g}, {min(v):.4g} to {max(v):.4g}" + (" differs" if s != first and unlikely(sides[first][k], d[k]) else "") if v else "never").ljust(30))
        print(k.ljust(52), *cells)
