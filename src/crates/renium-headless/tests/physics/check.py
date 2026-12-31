"""python check.py HEADLESS.EXE BUNDLE [FOLDER]: does this build still move everything as it did? About 25 seconds, for every release.

Runs the whole suite once with equal frames and compares each stage's bits over ten seconds with `reference.json`. A stage that differs is given
another try, three in all, and fails when it never came out as in the reference. Late frames and missing position samples don't count.
Some stages have more than one outcome; `hills` has a new one in almost every run and is left out.

The last digits can depend on the processor, so `reference.json` has a set for each kind, under the names of all processors that give the same.
A processor without a name there is judged by every set. When it fits none, it only needs a set of its own: the check says so, leaves what its
tries gave in FOLDER/learned.json and ends with 9. Learn from about ten tries, and only of programs that passed on a processor with a set.

python check.py learn LEARNED.json...   puts them into the reference"""
import hashlib, json, sys, tempfile, time, winreg
from pathlib import Path
import physics
from compare import Run
SECONDS, STEPS, REFERENCE, NEVER = 10, range(48, 2353, 48), Path(__file__).with_name("reference.json"), {"hills"}
# A million studs out the engine takes ever new ways, and normal Studio's own two recordings differ there too. So this stage is judged by where
# its two parts are at two steps, as far apart in x, y and z as its own ways ever were: x and z, which have steps of 0.06 studs there, came out
# the same to the bit in every recording, y at most 0.00001 apart.
PLACES = {"far 1000000": (0, .00001, 0)}


def processor():
    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0") as k: return winreg.QueryValueEx(k, "ProcessorNameString")[0].strip()


def prints(run):
    """For each stage four digits from the bits of all its bodies at every 48th step, `----` where no frame ended on that step."""
    if run.clean < STEPS[-1]: raise RuntimeError(f"a late frame at step {run.clean}")
    # A long frame can cover several physics steps without dropping any.
    samples = run.rows.keys() & {1152, 2304}
    if not samples: raise RuntimeError("no frame ended at either position sample (steps 1152 and 2304)")
    out = {s[1]: "".join(hashlib.sha256(run.hash[run.at[q], run.of == i].tobytes()).hexdigest()[:4] if q in run.at else "----" for q in STEPS) for i, s in enumerate(run.stages, 1) if s[1] not in NEVER | PLACES.keys()}
    out |= {s[1]: {str(q): run.rows[q][run.of == i, :3].tolist() for q in samples} for i, s in enumerate(run.stages, 1) if s[1] in PLACES}
    return out | {"masses, centres, materials": hashlib.sha256(json.dumps(run.d["statics"]).encode()).hexdigest()[:4] * len(STEPS)}


def same(k, a, b):
    """The same digits wherever both have some, at ten steps at least."""
    if k in PLACES: both = a.keys() & b.keys(); return bool(both) and all(abs(x - y) <= d for q in both for p, r in zip(a[q], b[q]) for x, y, d in zip(p, r, PLACES[k]))
    both = [(a[i:i + 4], b[i:i + 4]) for i in range(0, len(a), 4) if "----" not in (a[i:i + 4], b[i:i + 4])]; return len(both) >= 10 and all(x == y for x, y in both)


def learn(files):
    every = json.loads(REFERENCE.read_text("utf8"))
    for f in files:
        for name, runs in json.loads(Path(f).read_text("utf8")).items():
            for run in runs:
                if not all(run.get(k) for k in PLACES): continue
                seen = every.setdefault(next((n for n in every if name in n), name), {})
                for k, v in run.items():
                    for i, old in enumerate(seen.setdefault(k, [])):
                        if same(k, old, v): seen[k][i] = v | old if k in PLACES else "".join(v[j:j + 4] if old[j:j + 4] == "----" else old[j:j + 4] for j in range(0, len(v), 4)); break
                    else: seen[k].append(v)
    REFERENCE.write_text(json.dumps(every, indent=0) + "\n", "utf8", newline="\n")
    for name, seen in every.items(): print(name, len(seen), "entries;", {k: len(v) for k, v in seen.items() if len(v) > 1}, "have more than one outcome")


def wrong(now, right): return {k for k in right if k not in now or not any(same(k, now[k], r) for r in right[k])}


def check(exe, bundle, root):
    every, name, tries, turn, at, place = json.loads(REFERENCE.read_text("utf8")), processor(), [], 0, time.monotonic(), root / "physics.rbxlx"
    known = [n for n in every if name in n]; left = {n: set(every[n]) for n in known or every}
    place.write_text(physics.place(seconds=SECONDS, props=physics.EQUAL, plain=True), "utf8"); h = physics.Headless(exe, bundle, root, say=lambda *a: None); logs = physics.Logs(root)
    try:
        h("open", path=str(place))
        while all(left.values()) and len(tries) < 3 and time.monotonic() - at < 50:
            turn += 1; h("play", mode="run"); got = root / f"{turn}.json"; got.write_bytes(logs.wait(75)); h("stop")
            try: tries.append(prints(Run(got)))
            except RuntimeError as e: print("try", turn, "does not count:", e); continue
            for n in left: left[n] &= wrong(tries[-1], every[n])
            if all(left.values()): print("try", turn, "differs in", sorted(min(left.values(), key=len)))
    finally: h.end(); (root / "learned.json").write_text(json.dumps({name: tries}), "utf8")
    if not tries:
        print("no try without a late frame or a missed sample: the machine is too busy")
        return 1
    best = min(left, key=lambda n: len(left[n])); print(f"{len(every[best]) - len(left[best])} of {len(every[best])} as in the reference, {time.monotonic() - at:.0f} s")
    if new := {k for t in tries for k in wrong(t, every[best])} - left[best]: print("in one try a way that the reference does not know, in another one it knows:", sorted(new), "(see whether the engine takes it without our changes too, then learn it)")
    if not known: print("no reference for this processor," if left[best] else "this processor is not in the reference and gives the same:", *["learning it:"] * bool(left[best]), name)
    return bool(left[best]) and (1 if known else 9)


if __name__ == "__main__":
    if sys.argv[1] == "learn": learn(sys.argv[2:])
    else: sys.exit(check(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3] if len(sys.argv) > 3 else tempfile.mkdtemp()).resolve()))
