"""python stream.py place OUT.rbxlx [--default]       a place that records streaming by itself as soon as Play is pressed, in 45 seconds
python stream.py compare NAME=LOG[,LOG...] ...     sides beside each other, from the engine's logs or folders of them"""
import json, statistics, sys
from pathlib import Path
from physics import HERE, Logs, place


def build(default):
    settings = "" if default else '<int name="StreamingMinRadius">128</int><int name="StreamingTargetRadius">512</int><token name="StreamOutBehavior">2</token>'
    return place("Default", server="streamserver.luau", client="streamclient.luau", suite="streamclient.luau").replace('<bool name="StreamingEnabled">false</bool>', '<bool name="StreamingEnabled">true</bool>' + settings)


def measure(r):
    out = {"frames a second": r["fps"], "ask: ms until RequestStreamAroundAsync answers": r["asked"]}
    for phase in ("start", "far", "back", "arrive", "ride"):
        rows = [x for x in r["rows"] if x[0] == phase]
        for s in (.5, 1, 2, 5, 7.5) if phase != "ride" else (2, 5, 9):
            if rows[-1][1] < s * 1000: continue
            _, _, n, far, hole, whole, some = min(rows, key=lambda x: abs(x[1] - s * 1000)); k = f"{phase} + {s} s: "
            out |= {k + "plates": n, k + "farthest plate": far, k + "nearest hole": hole} | ({k + f"{m} models whole": w for m, w in zip(r["modes"], whole)} | {k + "models in part": sum(some)} if s in (2, 5) else {})
    return out


if __name__ == "__main__":
    if sys.argv[1] == "place": Path(sys.argv[2]).write_text(build("--default" in sys.argv), "utf8"); sys.exit()
    sides = {n: [measure(json.loads(r)) for f in logs.split(",") for r in Logs(f).new()] for n, logs in (a.split("=", 1) for a in sys.argv[2:])}
    print(" " * 48, *(f"{n} ({len(v)})".ljust(26) for n, v in sides.items()))
    for k in next(iter(sides.values()))[0]:
        print(k.ljust(48), *(f"{statistics.median(v):.4g}, {min(v):.4g} to {max(v):.4g}".ljust(26) for d in sides.values() if (v := [x[k] for x in d if k in x])))
