"""The physics suite: its place, the reader of its recordings, and the driver of renium-headless.

  python physics.py place OUT.rbxlx [--method Fixed|Adaptive|Default] [--want shape --want "drop Block"] [--seconds 20]   writes the place
  python physics.py place OUT.rbxlx --equal              the same with equal frames, where two runs agree in every stage
  python physics.py read FOLDER NAME LOG...        takes the recordings out of engine logs, as FOLDER/NAME-1.json, NAME-2.json

The place records its stages by itself whenever a test starts, and prints the recording, which the engine's log keeps. Nothing goes over the network."""
import base64, json, os, re, shutil, struct, subprocess, sys, threading, time
from pathlib import Path
HERE = Path(__file__).resolve().parent
TEN = ["drop Block", "tower", "Hinge motor", "Spring spring", "Rope rope", "AlignPosition", "hinge car with springs", "VehicleSeat", "R15 walks", "R15 jumps", "R15 climbs a truss", "water", "explosion, joints 1", "R15 ragdoll", "small at 500", "small at 2000"]
METHODS = dict(Default=0, Fixed=1, Adaptive=2)
# Roblox's fixed simulation: every frame is a whole number of four steps, so also what follows the frame, such as a character, comes out the same twice
EQUAL = "".join(f'<token name="{k}">{v}</token>' for k, v in dict(UseFixedSimulation=2, AuthorityMode=0, NextGenerationReplication=2, PlayerScriptsUseInputActionSystem=2, SignalBehavior2=2).items())


def place(method="Fixed", want=None, seconds=20, props="", here=HERE, server="server.luau", client=None, suite="suite.luau", times=None, plain=None):
    n = 0
    def item(cls, name, props="", kids="", source=None):
        nonlocal n; n += 1
        code = f'<ProtectedString name="Source"><![CDATA[{(here / source).read_text("utf8")}]]></ProtectedString>' if source else ""
        return f'<Item class="{cls}" referent="R{n}"><Properties><string name="Name">{name}</string>{props}{code}</Properties>{kids}</Item>'
    key, job = b"Job", json.dumps(dict(want=want, seconds=seconds, times=times, plain=plain)).encode(); blob = struct.pack("<II", 1, len(key)) + key + b"\x02" + struct.pack("<I", len(job)) + job
    attributes = f'<BinaryString name="AttributesSerialize">{base64.b64encode(blob).decode()}</BinaryString>'
    spawn = '<bool name="Anchored">true</bool><Vector3 name="size"><X>12</X><Y>1</Y><Z>12</Z></Vector3>'
    return ('<roblox version="4"><External>null</External><External>nil</External>'
            + item("Workspace", "Workspace", f'<token name="PhysicsSteppingMethod">{METHODS[method]}</token><bool name="StreamingEnabled">false</bool><float name="FallenPartsDestroyHeight">-1000000</float>{props}', item("SpawnLocation", "Spawn", spawn))
            + item("ServerScriptService", "ServerScriptService", "", item("Script", "Server", attributes, source=server))
            + item("ReplicatedStorage", "ReplicatedStorage", "", item("ModuleScript", "Suite", source=suite) + item("RemoteEvent", "Report"))
            + (item("StarterPlayer", "StarterPlayer", "", item("StarterPlayerScripts", "StarterPlayerScripts", "", item("LocalScript", "Client", source=client))) if client else "")
            + "</roblox>")


class Logs:
    """The recordings in the engine logs of a file or of the `Logs` folders under a folder, in the order they were printed."""
    def __init__(self, folder): self.folder, self.at, self.parts = Path(folder), {}, {}
    def new(self):
        """What became complete since the last call."""
        out = []
        for f in sorted(self.folder.glob("**/Logs/*.log")) if self.folder.is_dir() else [self.folder]:
            with open(f, "rb") as h: h.seek(self.at.get(f, 0)); data = h.read()
            data = data[:data.rfind(b"\n") + 1]; self.at[f] = self.at.get(f, 0) + len(data); got = self.parts.setdefault(f, {})
            at = data.find(b"Script 'ServerScriptService.Server'")
            if at >= 0: raise RuntimeError("a script died: " + data[max(0, at - 600):at + 600].decode("utf8", "replace"))
            for who, i, n, s in re.findall(rb"@(\w*)@(\d+)/(\d+) ([^\r\n]*)", data): # `who`: the processes of a test with a server
                mine = got.setdefault(who, {})
                if i == b"1": mine.clear()
                mine[int(i)] = s
                if len(mine) == int(n): out.append(b"".join(mine[k] for k in sorted(mine))); mine.clear()
        return out
    def wait(self, seconds):
        end = time.monotonic() + seconds
        while not (got := self.new()):
            if time.monotonic() > end: raise TimeoutError(f"no recording after {seconds} s; pieces so far {[len(p) for f in self.parts.values() for p in f.values()]}")
            time.sleep(.3)
        return got[0]


class Headless:
    def __init__(self, exe, bundle, root, size="1280x720", say=print, env=None):
        root = Path(root); (root / "AppData/Local").mkdir(parents=True, exist_ok=True); (root / "Plugins").mkdir(exist_ok=True); self.say, self.n, self.err = say, 0, root / "stderr.txt"
        # A person's Studio has Roblox's experiment settings, which it reads at its start. A new profile has none.
        ours, own = (Path(at, "Roblox/ClientSettings/StudioIxpSettings.json") for at in (os.environ.get("LOCALAPPDATA", root), root / "AppData/Local"))
        if ours.is_file() and not own.exists(): own.parent.mkdir(parents=True, exist_ok=True); shutil.copy2(ours, own)
        env = dict(os.environ, RENIUM_ISOLATE_DIR=str(root), **{k: str(root) for k in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP")}, **(env or {}))
        self.p = subprocess.Popen([str(exe), "--bundle", str(bundle), "--size", size, "--linger", "2", "--trace", str(root / "trace.log")], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(self.err, "w"), text=True, encoding="utf8", env=env, cwd=root,
                                  creationflags=0x08000000 if os.name == "nt" else 0)  # no console window
    def __call__(self, method, quiet=False, **params):
        self.n += 1; at = time.monotonic()
        limit = max(120, params.get("timeout", 0) + 30)
        watch = threading.Timer(limit, self.p.kill); watch.start()
        try:
            self.p.stdin.write(json.dumps(dict(id=self.n, method=method, params=params)) + "\n"); self.p.stdin.flush()
            line = self.p.stdout.readline()
        finally: watch.cancel()
        if not line.endswith("\n"):
            if time.monotonic() - at >= limit: raise TimeoutError(f"{method}: no answer after {limit} s")
            raise RuntimeError(f"the driver ended during {method}: " + self.err.read_text(errors="replace")[-800:])
        r = json.loads(line)
        if r["id"] != self.n: raise RuntimeError(f"{method}: answer {r['id']} instead of {self.n}")
        if not quiet or "error" in r: self.say(method, str({k: v for k, v in params.items() if k != "code"})[:90], "->", str(r.get("result", r.get("error")))[:1500], f"({time.monotonic() - at:.2f} s)")
        if "error" in r: raise RuntimeError(f"{method}: {r['error']}")
        return r["result"]
    def result(self, code, timeout=60, on=None):
        """What `code` leaves in the global OUT, which may be longer than one message."""
        where = dict(on=on) if on else {}; n = self("run", code=code + "\nreturn #OUT", timeout=timeout, **where)["values"][0]; size = 45000
        part = 'return buffer.tostring(game:GetService("EncodingService"):Base64Encode(buffer.fromstring(OUT:sub({}, {}))))'
        return b"".join(base64.b64decode(self("run", True, code=part.format(i + 1, i + size), **where)["values"][0]) for i in range(0, n, size)).decode()
    def end(self):
        self.p.stdin.close()
        try: code = self.p.wait(20)
        except subprocess.TimeoutExpired: self.p.kill(); self.p.wait(10); raise
        if code: raise RuntimeError(f"the driver exited with {code}: " + self.err.read_text(errors="replace")[-800:])


if __name__ == "__main__":
    import argparse
    p = argparse.ArgumentParser(); p.add_argument("what", choices=("place", "read")); p.add_argument("out", type=Path); p.add_argument("rest", nargs="*")
    p.add_argument("--method", default="Fixed"); p.add_argument("--want", action="append"); p.add_argument("--seconds", type=int, default=20); p.add_argument("--set", action="append", default=[]); p.add_argument("--equal", action="store_true", help="frames of a whole number of four steps"); p.add_argument("--server", default="server.luau"); p.add_argument("--client"); p.add_argument("--suite", default="suite.luau"); p.add_argument("--times", type=float, nargs="*"); a = p.parse_args()
    if a.what == "place":
        a.out.write_text(place(a.method, [y for w in a.want for y in (TEN if w == "ten" else [w])] if a.want else None, a.seconds, "".join(a.set) + EQUAL * a.equal, HERE, a.server, a.client, a.suite, a.times), "utf8")
    else:
        for i, r in enumerate((r for log in a.rest[1:] for r in Logs(log).new()), 1): (a.out / f"{a.rest[0]}-{i}.json").write_bytes(r); print(a.out / f"{a.rest[0]}-{i}.json", len(r))
