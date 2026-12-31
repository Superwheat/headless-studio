"""A script that asks for the next test as soon as the one before has ended, with the real engine and without a window. Each of its tests is stopped from
outside. The engine died of it (f97aa296b), or a start was lost. live.sh NAME behind.py --engine studio --needs headless"""
import json, os, subprocess, sys, tempfile, threading, time
EXE = None  # live.sh sends no renium-headless.exe: where it lies on that machine
from pathlib import Path

sys.path.insert(0, str(Path(sys.argv[0]).parent)); T = time.monotonic()
ASK = """local s = game:GetService("StudioTestService")
task.spawn(function() for i = 1, 2000 do local t = os.clock() local ok, e = pcall(s.ExecutePlayModeAsync, s, {}) print("ENDED", i, ok, e, os.clock() - t) if not ok then task.wait(.2) end end end) return 1"""
FLOOR = '<roblox version="4"><Item class="Workspace"><Properties/><Item class="Part"><Properties><bool name="Anchored">true</bool><Vector3 name="size"><X>512</X><Y>4</Y><Z>512</Z></Vector3></Properties></Item></Item></roblox>'


def steps(app):
    folder = Path(tempfile.mkdtemp(dir=app.root)); (folder / "AppData/Local").mkdir(parents=True); (folder / "place.rbxlx").write_text(FLOOR)
    env = os.environ | {k: str(folder) for k in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP")}; env.pop("RENIUM_ISOLATE_DIR", None)
    p = subprocess.Popen([EXE or str(Path(sys.argv[1]) / "bin/renium-headless.exe"), "--bundle", sys.argv[2]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf8", env=env, cwd=folder); n = 0
    threading.Timer(130, p.kill).start()
    def ask(method, **params):
        nonlocal n; n += 1; p.stdin.write(json.dumps(dict(id=n, method=method, params=params)) + "\n"); p.stdin.flush()
        for line in p.stdout:
            try: a = json.loads(line)
            except ValueError: print("said:", line.strip()[:300], flush=True); continue
            if a.get("id") == n: return a
        raise RuntimeError(f"the program ended with {p.wait()} at {method}")
    def say(*a): print(f"{time.monotonic() - T:7.2f}", *a, flush=True)
    say("open", str(ask("open", path=str(folder / "place.rbxlx")))[:300]); pid = [q["pid"] for q in ask("status")["result"]["processes"]]; say("engine", pid, ask("run", code=ASK))
    begun, late, waits, end = 0, [], [], time.monotonic() + 75
    while time.monotonic() < end:
        at = time.monotonic()
        while time.monotonic() - at < 20 and not ask("status")["result"]["play"].startswith("Running"): time.sleep(.05)
        s = ask("status")["result"]
        if not s["play"].startswith("Running"): late.append(begun); say("no test after 20 s", s); break
        begun += 1; waits.append(round(time.monotonic() - at, 2)); a = ask("stop"); "error" in a and say("stop", a)
        begun == 1 and say(s)
    s = ask("status")["result"]; say(begun, "tests, seen after", waits); say("lost", late); same = s["processes"][0]["pid"] == pid[0]; say("the same engine" if same else "ANOTHER ENGINE")
    ask("stop"); out = ask("run", code='local n, bad = 0, {} for _, l in game:GetService("LogService"):GetLogHistory() do if l.message:find("^ENDED") then n += 1 if l.message:find("false") then table.insert(bad, l.message) end end end return n, #bad, bad[1]')
    say("the script heard", str(out)[:600]); p.stdin.close(); say("ended with", p.wait(25)); app.failures += bool(late) + (not same) + (begun < 5)
