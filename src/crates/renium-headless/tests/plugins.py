"""Exercise local plugins through the same requests as a user. See docs/polish/third-party-plugins.md."""
import argparse
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from queue import Queue
import runpy
import shutil
import socket
import subprocess
import sys
import threading
import time
from pathlib import Path

Program = runpy.run_path(str(Path(__file__).with_name("requests.py")))["Program"]
FILES = {Path(f).stem: f for f in (
    "Rojo.rbxm Argon.rbxm mcp_plugin.rbxm TagEditor.rbxm ResizeAlign.rbxm GapFill.rbxm MaterialFlip.rbxmx "
    "redupe.rbxm F3X3.rbxmx Brushtool.rbxm Hoarcekat.rbxm Flipbook.rbxm UILabs.rbxm"
).split()}
EXTRA = ("ExtraScale", "PartToTerrain", "QuentyTerrain", "ModelReflect", "GUIHelper", "PathPlugin")
FILES.update({n: n + ".rbxm" for n in EXTRA})
SCENE = """
for _, p in workspace:GetChildren() do
    if p:IsA("BasePart") and not p:IsA("Terrain") or p:IsA("Model") or p:IsA("Folder") then p:Destroy() end
end
for i, x in {-12, -4, 4, 12} do
    local p = Instance.new("Part", workspace)
    p.Name, p.Anchored, p.Size, p.Position = "P"..i, true, Vector3.new(4,4,4), Vector3.new(x,2,0)
end
workspace.CurrentCamera.CFrame = CFrame.lookAt(Vector3.new(-12,14,26), Vector3.new(-12,2,0))
game.Selection:Set({workspace.P1})
"""
STORY = """
local f = Instance.new("Folder", game.ReplicatedStorage)
f.Name = "Stories"
local b = Instance.new("ModuleScript", f)
b.Name, b.Source = "Try.storybook", "return { name='Try', storyRoots={script.Parent} }"
local s = Instance.new("ModuleScript", f)
s.Name = "Knob.story"
s.Source = [[return function(target)
    local button = Instance.new("TextButton", target)
    button.Size, button.Text = UDim2.fromOffset(120,40), "Click 0"
    local n = 0
    button.Activated:Connect(function() n += 1 button.Text = "Click " .. n end)
    return function() button:Destroy() end
end]]
local other = s:Clone()
other.Name, other.Parent = "Thing.story", game.ReplicatedStorage
"""


def click(at):
    return {"mouse": "left", "at": at}


class Studio(Program):
    STARTUP = 30

    def run(self, code):
        return self("run", code=code, on="edit")["values"]

    def expect(self, condition, timeout=5):
        self("wait", on="edit", until=condition, timeout=timeout)

    def point(self, x, y, z, frame="CFrame.identity"):
        return self.run(f"local v = workspace.CurrentCamera:WorldToViewportPoint({frame} * Vector3.new({x},{y},{z})) return v.X, v.Y")

    def send(self, *events, panel=None):
        target = {"panel": panel} if panel else {"on": "edit"}
        self("input", events=list(events), **target)

    def shown(self, panel=None):
        return self("look", **({"panel": panel} if panel else {"on": "edit"}))["shows"]

    def controls(self, kind, name, matches):
        # A plugin can yield before registering its toolbar or dock. Rojo asks GitHub for a
        # newer version first, and looking up that name alone has taken five seconds.
        end = time.monotonic() + self.STARTUP
        while not (found := [c for c in self("plugins")[kind] if matches(c)]):
            if time.monotonic() >= end:
                raise TimeoutError(f"No {kind} registered for {name}")
            time.sleep(.1)
        return found

    def button(self, name, owner=""):
        buttons = self.controls("buttons", name, lambda b: b["text"] == name and
                                (not owner or b["id"].startswith("user_" + owner + ".")))
        return self("press", id=buttons[0]["id"])

    def panels(self, name):
        # Mac Studio uses instance IDs. Find the dock by title, then address it by ID.
        return self.controls("panels", name, lambda p: p["title"] != "Rojo Sound Player"
                             and p["title"].replace(" ", "").lower().startswith(name.lower()))

    def panel(self, name):
        p = self.panels(name)[0]
        if not p["open"]:
            self.button({"TagEditor": "Tag Window", "UILabs": "UI Labs"}.get(name, name))
        return p["id"]

    def faces(self, *points):
        for point in points:
            self.send({"state": "move", "at": point}, {"wait": .2}, click(point), {"wait": .25})

    def drag(self, start, end):
        moves = [{"state": "move", "at": [a + (b-a)*t/7 for a, b in zip(start, end)]} for t in range(1, 8)]
        self.send({"state": "move", "at": start}, {"wait": .3}, dict(click(start), state="down"), {"wait": .2},
                  *moves, {"wait": .3}, {"mouse": "left", "state": "up"}, {"wait": .3})


def geometry(h, name):
    if name == "ResizeAlign":
        h.run("""
            workspace.CurrentCamera.CFrame = CFrame.lookAt(Vector3.new(-4,30,24), Vector3.new(-4,5,0))
            workspace.P3.CFrame = CFrame.new(0,11,0) * CFrame.Angles(0,0,math.rad(30))
            workspace.P3.Size = Vector3.new(16,1,4)
        """)
        h.button(name)
        h.send(click("Extend Up To"), {"wait": .3})
        h.faces(h.point(-4, 4, 0), h.point(2, .5, 0, "workspace.P3.CFrame"))
        # The high edge of the extended face at x=-2 meets the top of the slope.
        h.expect("math.abs(workspace.P2.Size.Y - (11 - 1/math.sqrt(3))) < .001")
    elif name == "GapFill":
        h.button(name)
        h.faces(h.point(5.8, 4, 0), h.point(10.2, 4, 0))
        h.expect("workspace.Part.Position == Vector3.new(8,2,0) and workspace.Part.Size == Vector3.new(4,4,4)")
    elif name == "MaterialFlip":
        h.button(name)
        h.faces(h.point(-12, 4, 0))
        h.expect("workspace.P1.CFrame.RightVector.Z < -.999")
    elif name == "redupe":
        h.run("game.Selection:Set({workspace.P3})")
        h.button("Redupe")
        if any(v["text"] == "Got it!" for v in h.shown()):
            h.send(click("Got it!"), {"wait": .4})
        h.drag([397, 167], [502, 160])
        h.send(click("PLACE [5] COPIES"), {"wait": .3})
        h.run("""
            -- The copies exist in preview too. Placing them selects the last one.
            assert(game.Selection:Get()[1].Position.X == 20)
            local copies = {}
            for _, p in workspace:GetChildren() do
                if p.Name == "P3" then copies[p.Position.X] = true end
            end
            for x = 4, 20, 4 do assert(copies[x], "missing P3 at "..x) end
        """)
        return
    elif name == "F3X3":
        name = "Building Tools by F3X"
        h.button(name)
        h.faces(h.point(-12, 2, 2))
        h.send({"key": "Z"}, {"wait": .5})
        y = next(v for v in h.shown() if v["class"] == "TextBox" and v["text"] == "2")
        h.send(click(y["at"]), {"text": "9"}, {"key": "Return"}, {"wait": .4})
        h.expect("workspace.P1.Position == Vector3.new(-12,9,0)")
        h.send(click("DeleteButton"), {"wait": .3})
        h.expect("not workspace:FindFirstChild('P1')")
    h.button(name)


def panel(h, name):
    p = h.panel(name)

    def shown():
        return [v["text"] for v in h.shown(p) if v.get("text")]

    def tap(text):
        h.send(click(text), {"wait": .4}, panel=p)

    if name in ("UILabs", "Brushtool"):
        # The default dock can be too small to reach the story or the brushes.
        h("capture", panel=p, path=str(h.port.parent / "panel.png"), width=700, height=1000)
    h("wait", seconds=.5)
    if name == "TagEditor":
        if "Lava" not in shown():
            h.send(click("Add new tag..."), {"text": "Lava"}, {"key": "Return"}, {"wait": .3}, panel=p)
        tap("Checkbox")
        h.expect("workspace.P1:HasTag('Lava')")
    elif name == "Brushtool":
        h.run("""
            local f = Instance.new("Part", workspace)
            f.Name, f.Anchored, f.Size, f.Position = "Floor", true, Vector3.new(80,1,80), Vector3.new(0,-.5,0)
            workspace.P2.Parent = game.ReplicatedStorage
            game.Selection:Set({game.ReplicatedStorage.P2})
        """)
        if "Click to Start" in shown():
            tap("Click to Start")
        if "Activate Brush" not in shown():
            tap("Add")
        tap("Activate Brush")
        h.drag(h.point(4, 0, 8), h.point(16, 0, 8))
        tap("Deactivate Brush")
        h.expect("workspace:FindFirstChild('P2', true)")
        h.run("""
            for _, item in workspace:GetDescendants() do
                if item.Name == "P2" then item:Destroy() end
            end
            game.ReplicatedStorage.P2:Destroy()
        """)
    else:
        if name == "Flipbook" and "Done" in shown():
            tap("Done")
        def counter():
            return next((int(t[6:]) for t in shown() if t.startswith("Click ")), None)
        n = counter()
        if n is None:
            if name == "Hoarcekat":
                tap("Thing")
            else:
                if "Knob" not in shown():
                    tap("Try")
                tap("Knob")
            n = 0
        tap(f"Click {n}")
        tap(f"Click {n+1}")
        assert counter() == n+2, shown()
    h("press", id=p)


def extra(h, name):
    if name == "PathPlugin":
        h.run("workspace.P1.Size, workspace.P1.Position = Vector3.new(4,1,20), Vector3.new(0,8,0)")
        h.button("Path Plugin")
        panel = h.panels(name)[0]["id"]
        h.send(click("No Track Selected"), click("Render Path"), panel=panel)
        h.expect("workspace:FindFirstChild('Path') and (workspace.Path.P1.Position - Vector3.new(0,8,20)).Magnitude < .01")
        h.button("Path Plugin")
        return

    if name == "ModelReflect":
        h.run("""
            local m = Instance.new("Model", workspace)
            workspace.P1.Position = Vector3.new(-12,6,0)
            workspace.P1.Parent = m
            workspace.P2.Size, workspace.P2.Position = Vector3.new(32,2,32), Vector3.new(-12,0,0)
            game.Selection:Set({m})
        """)
        h.button("Reflect")
        h.faces(h.point(-6, 1, 0))
        # The plane is at y=1. The selected copy and the original straddle it.
        h.expect("(game.Selection:Get()[1].P1.Position - Vector3.new(-12,-4,0)).Magnitude < .001")
        h.run("assert(#workspace:GetPartBoundsInBox(CFrame.new(-12,6,0), Vector3.one) == 1, 'lost the original')")
        return

    if name in ("ExtraScale", "GUIHelper"):
        h.run("""
            local label = Instance.new("TextLabel", Instance.new("ScreenGui", game.StarterGui))
            label.Size = UDim2.fromOffset(128,36)
            game.Selection:Set({label})
        """)
        if name == "ExtraScale":
            h.button("Scale Text")
            h.expect("game.Selection:Get()[1].TextScaled and game.Selection:Get()[1]:FindFirstChildOfClass('UITextSizeConstraint')")
        else:
            panel = h.panels(name)[0]
            assert panel["open"], "GUI Helper asked to start open on the left"
            h.send(click("Center Align"), panel=panel["id"])
            h.expect("game.Selection:Get()[1].Position == UDim2.fromScale(.5,.5) and game.Selection:Get()[1].AnchorPoint == Vector2.new(.5,.5)")
        h.run("game.Selection:Get()[1].Parent:Destroy()")
        return

    h.run("""
        workspace.P1.Size, workspace.P1.Position = Vector3.new(12,12,12), Vector3.new(6,6,6)
        workspace.CurrentCamera.CFrame = CFrame.lookAt(Vector3.new(12,20,36), workspace.P1.Position)
    """)
    if name == "PartToTerrain":
        # This plugin translates its button and panel title together. In English
        # the other terrain plugin has the same button caption.
        button = h.controls("buttons", name, lambda b: b["id"].startswith(f"user_{name}."))[0]
        h("press", id=button["id"])
        p = h.controls("panels", name, lambda p: p["title"] == button["text"])[0]["id"]
        h.send(click("Grass"), panel=p)
        h.faces(h.point(6, 6, 6))
        h("press", id=p)
    else:
        h.button("Part to Terrain", name)
        h.send(click("ConvertButton"), {"wait": .4})
        h.button("Part to Terrain", name)
    h.run("""
        local m,o = workspace.Terrain:ReadVoxels(Region3.new(Vector3.zero,Vector3.new(12,12,12)),4)
        workspace.Terrain:Clear()
        assert(m[2][2][2] == Enum.Material.Grass and o[2][2][2] == 1, "expected solid grass")
    """)
    assert h.run("return workspace:FindFirstChild('P1') ~= nil") == [name == "QuentyTerrain"]


@contextmanager
def serve(store, root, name):
    folder = root / name
    src = folder / "src"
    src.mkdir(parents=True)
    tree = {"$className": "DataModel", "ReplicatedStorage": {name + "Folder": {"$path": "src"}}}
    (folder / "default.project.json").write_text(json.dumps({"name": name + "Test", "tree": tree}))
    file = src / f"From{name}.luau"
    file.write_text("return 0")
    if name == "Rojo":
        # Rojo's default 34872 can be taken by an outgoing connection under Wine.
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = str(sock.getsockname()[1])
        tool = "rojow/rojo.exe" if os.name == "nt" else "rojo"
        args = ["serve", "--address", "127.0.0.1"]
    else:
        port = "8000"
        tool = "argon/argon.exe" if os.name == "nt" else "argon"
        args = ["serve", "--yes", "--host", "127.0.0.1"]
    exe = store / "tools" / tool
    if name == "Argon":
        # On first launch Argon moves its own executable into HOME, also on Windows.
        if os.name == "nt":
            for dll in exe.parent.glob("*.dll"):
                shutil.copy(dll, folder)
        exe = shutil.copy(exe, folder)
    with (folder / "server.log").open("w") as log:
        p = subprocess.Popen([exe, *args, "--port", port], cwd=folder,
                             stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                             env=dict(os.environ, HOME=str(folder), APPDATA=str(folder), LOCALAPPDATA=str(folder)),
                             creationflags=subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0)
        try:
            yield p, file, port
        finally:
            p.terminate()
            p.wait(10)


def sync(h, name, service, i):
    process, file, port = service
    assert process.poll() is None, (name, "server exited", process.returncode)
    script = f"game.ReplicatedStorage:FindFirstChild('{file.stem}',true)"
    if not i:
        panel = h.panel(name)
        if name == "Rojo":
            h.send(click("Port"), {"text": port}, panel=panel)
        end = time.monotonic() + 20
        # Argon connects on its own. Its Connect button can disappear between look and input.
        while name == "Rojo" and h.run(f"return {script} ~= nil") != [True]:
            if time.monotonic() > end:
                raise TimeoutError(f"{name} did not connect")
            # Rojo can move the confirmation into a new panel.
            for p in h.panels(name):
                if p["open"]:
                    labels = [v["text"] for v in h.shown(p["id"])]
                    action = next((t for t in labels if t in ("Connect", "Proceed", "Accept", "Retry")), None)
                    if action:
                        h.send(click(action), {"wait": .5}, panel=p["id"])
            time.sleep(.2)
        h.expect(f"{script} and {script}.Source:find('return 0')", timeout=20)
        for p in h.panels(name):
            if p["open"]:
                h("press", id=p["id"])
    file.write_text(f"return {i+1}")
    h.expect(f"{script} and {script}.Source:find('return {i+1}')", timeout=15)


@contextmanager
def mcp():
    commands, replies = [], Queue()
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args): pass
        def do_GET(self):
            body = json.dumps(commands.pop()).encode() if commands else b""
            if not body: time.sleep(.2)
            self.send_response(200 if body else 423)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if body: self.wfile.write(body)
        def do_POST(self):
            replies.put(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(200)
            self.end_headers()
    # The plugin asks at this port only. Another run on this computer may have it for a while.
    end = time.monotonic() + 300
    while True:
        try:
            server = ThreadingHTTPServer(("127.0.0.1", 44755), Handler)
            break
        except OSError:
            if time.monotonic() > end:
                raise
            time.sleep(1)
    with server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield commands, replies
        finally:
            server.shutdown()


def session(a, names, root, stack):
    root.mkdir(parents=True)
    place = root / "blank.rbxlx"
    place.write_text('<roblox version="4"></roblox>')
    plugins = [x for n in names for x in ("--plugin", a.store / ("extra" if n in EXTRA else "files") / FILES[n])]
    servers = {n: stack.enter_context(serve(a.store, root, n)) for n in names if n in ("Rojo", "Argon")}
    if "mcp_plugin" in names:
        commands, replies = stack.enter_context(mcp())
    size = ("--size", "1280x960") if names[0] in EXTRA else ()
    exe = "renium-headless.exe" if os.name == "nt" else "renium-headless"
    h = Studio(a.bin / exe, a.bundle, root, "--no-plugins", *size, *plugins)
    failures = 0
    try:
        h("open", path=str(place), timeout=90)
        if "PathPlugin" in names:
            # Path Plugin clears the selection when it builds its controls.
            h.expect("game:GetService('PhysicsService'):IsCollisionGroupRegistered('PathPluginPreview')", timeout=h.STARTUP)
        h.run(STORY)
        for i in range(a.rounds):
            if i:
                h("play", mode="solo", timeout=75)
                h("stop", timeout=45)
            for name in names:
                try:
                    started = time.monotonic()
                    h.run(SCENE)
                    if name == "mcp_plugin":
                        command = f"local p=Instance.new('Part',workspace) p.Name='FromMCP{i}' print('made it')"
                        commands.append({"id": str(i), "args": {"RunCode": {"command": command}}})
                        h.expect(f"workspace:FindFirstChild('FromMCP{i}')", timeout=15)
                        reply = replies.get(timeout=10)
                        assert reply["id"] == str(i) and reply["success"] and "made it" in reply["response"], reply
                    elif name in servers:
                        sync(h, name, servers[name], i)
                    elif name in EXTRA:
                        extra(h, name)
                    elif name in ("Hoarcekat", "Flipbook", "UILabs", "TagEditor", "Brushtool"):
                        panel(h, name)
                    else:
                        geometry(h, name)
                    print("OK", name, i, round(time.monotonic() - started, 2), flush=True)
                except Exception as e:
                    print("FAIL", name, i, repr(e)[:280], flush=True)
                    failures += 1
    finally:
        h("close")
        h.p.wait(40)
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    absolute = lambda path: Path(path).absolute()
    parser.add_argument("bin", type=absolute)
    parser.add_argument("out", type=absolute)
    parser.add_argument("--bundle", type=absolute, required=True)
    parser.add_argument("--store", type=absolute, default=Path("C:/rbx/day/hlplug"))
    parser.add_argument("--only", nargs="+", choices=FILES, default=list(FILES))
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--alone", action="store_true")
    a = parser.parse_args()
    if a.rounds < 1:
        parser.error("--rounds must be positive")
    # Quenty's conversion window needs room. Keep the existing drag tests at 640x360.
    groups = [[n] for n in a.only] if a.alone else [
        [n for n in a.only if (n in EXTRA) == extra] for extra in (False, True)
    ]
    bad = 0
    for i, names in enumerate(groups):
        if not names:
            continue
        with ExitStack() as stack:
            bad += session(a, names, a.out / str(i), stack)
    print("PLUGINS", bad, "failed")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
