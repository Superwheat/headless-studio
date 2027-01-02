"""python requests.py HEADLESS.EXE BUNDLE [FOLDER]: does every request still do what docs/HEADLESS.md says? Two to four minutes, for every build.

One program behind a port file, as rbx uses it, gets each request with each of its parameters, and what came of it is looked up: the file, the
picture, what the game saw. At the end it is asked for its own list of requests, and one that was not used here fails the check, so a new one needs
its line here. Only `placeId` and `universeId` are left out: they need a published place. The parts run beside each other, up to nine Studios at
once: see main() for where a new check belongs."""
import base64, contextlib, ctypes, functools, json, os, re, shutil, signal, socket, stat, struct, subprocess, sys, tempfile, threading, time, urllib.request
from concurrent import futures
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from xml.etree import ElementTree
HIDDEN = 0x08000000 if os.name == "nt" else 0  # no console window
EXPERIMENTS = "Roblox/ClientSettings/StudioIxpSettings.json"
SEEN, BAD, NEVER = set(), [], {"open placeId", "open universeId", "open version"}
# Without the second setting the first Play sets it, and the place counts as changed.
PLACE = """<roblox version="4"><Item class="HttpService"><Properties><bool name="HttpEnabled">true</bool></Properties></Item>
<Item class="TextChatService"><Properties><bool name="ChatTranslationFTUXShown">true</bool></Properties></Item>%s</roblox>"""
SCENE = """local wall = Instance.new('Part', workspace) wall.Name = 'Wall' wall.Anchored = true wall.Size = Vector3.new(400, 400, 1) wall.Position = Vector3.new(0, 0, -50) wall.Material = Enum.Material.Neon wall.Color = Color3.new(1, 0, 0)
local floor = Instance.new('Part', workspace) floor.Name = 'Floor' floor.Anchored = true floor.Size = Vector3.new(200, 1, 200) floor.Position = Vector3.new(0, -5, 0)
workspace.CurrentCamera.CFrame = CFrame.new(0, 0, 0) workspace.CurrentCamera.Focus = CFrame.new(0, 0, -10)
local s = Instance.new('LocalScript', game:GetService('StarterPlayer').StarterPlayerScripts) s.Source = [[
local uis, me, seen = game:GetService('UserInputService'), game:GetService('Players').LocalPlayer, {}
local function note(x) seen[x] = true local all = {} for k in seen do table.insert(all, k) end me:SetAttribute('Seen', table.concat(all, ' ')) end
uis.InputBegan:Connect(function(i) note(i.UserInputType.Name .. i.KeyCode.Name) end)
uis.InputEnded:Connect(function(i) note('-' .. i.UserInputType.Name .. i.KeyCode.Name) end)
uis.InputChanged:Connect(function(i) note(i.UserInputType.Name .. i.KeyCode.Name) if i.UserInputType.Name == 'MouseWheel' then me:SetAttribute('Wheel', (me:GetAttribute('Wheel') or 0) + i.Position.Z) end if i.UserInputType.Name == 'MouseMovement' then me:SetAttribute('Mouse', `{i.Position.X}`) end end)
local gui = Instance.new('ScreenGui', me:WaitForChild('PlayerGui')) gui.IgnoreGuiInset = true gui.ResetOnSpawn = false
local bar = Instance.new('Frame', gui) bar.BackgroundColor3, bar.BorderSizePixel = Color3.new(0, 1, 0), 0
local t = os.clock() game:GetService('RunService').RenderStepped:Connect(function() local x = (os.clock() - t) / 4 % 1 bar.Position, bar.Size = UDim2.fromScale(x * .95, .95), UDim2.fromScale(.05, .05) end)
local box = Instance.new('TextBox', gui) box.Name, box.Size, box.Position, box.ClearTextOnFocus, box.Text = 'Box', UDim2.fromOffset(100, 30), UDim2.fromOffset(500, 300), true, ''
local flat = Instance.new('TextLabel', gui) flat.Name, flat.Size, flat.Position, flat.Text = 'Flat', UDim2.fromOffset(100, 0), UDim2.fromOffset(500, 340), ('no height é'):sub(1, -2)
local sound = Instance.new('Sound', gui) sound.SoundId, sound.Looped, sound.Volume = 'rbxasset://sounds/action_jump.mp3', true, 3 sound:Play()]]
local ends = Instance.new('Script', game:GetService('ServerScriptService')) ends.Source = "local S = game:GetService('StudioTestService') local n = S:GetTestArgs() if n == 8 then task.wait(4) end if n == 6 or n == 8 or workspace:GetAttribute('Once') then S:EndTest(7) end"
return #workspace:GetChildren()"""
SCRIPT = "game:GetService('StarterPlayer').StarterPlayerScripts.LocalScript"
EDITOR = "local E, s = game:GetService('ScriptEditorService'), " + SCRIPT
PRINT_LAST = "game.Close:Connect(function() print('closed', workspace) end)"
EDIT_SCRIPT = EDITOR + " assert(E:OpenScriptDocumentAsync(s)) local d = E:FindScriptDocument(s) assert(d:EditTextAsync('-- test\\n',1,1,1,1)) assert(d:CloseAsync())"
EDITED = "return " + SCRIPT + ".Source:sub(1,7) == '-- test'"
PLUGIN = """local screen = workspace.CurrentCamera.ViewportSize
local width = game:GetService('TextService'):GetTextSize('Sample ش語🙂', 18, Enum.Font.SourceSans, Vector2.new(500,500)).X
local bar, note = plugin:CreateToolbar('Probe'), function(k, v) workspace:SetAttribute(k, v) end
local function button(text, click) local b = bar:CreateButton(text, '', '', text) b.Click:Connect(function() click(b) end) return b end
local gui = plugin:CreateDockWidgetPluginGui('Panel', DockWidgetPluginGuiInfo.new(Enum.InitialDockState.Float, false, true, 700, 200)) gui.Title = 'Probe panel'
local back = Instance.new('Frame', gui) back.Size, back.BackgroundColor3 = UDim2.fromScale(1, 1), Color3.new(0, 1, 0)
local icon = Instance.new('ImageLabel', back) icon.Name, icon.Size, icon.Image = 'ProbeIcon', UDim2.fromOffset(16, 16), 'rbxasset://textures/face.png'
icon:SetAttribute('StartupWidth', width) icon:SetAttribute('StartupScreen', screen)
local box = Instance.new('TextBox', back) box.Name, box.Size, box.Position, box.Text, box.PlaceholderText = 'Word', UDim2.fromOffset(80, 20), UDim2.fromOffset(10, 40), '', 'a word'
box.FocusLost:Connect(function() note('Committed', box.Text) end)
local scroll = Instance.new('ScrollingFrame', back) scroll.Position, scroll.Size, scroll.CanvasSize = UDim2.fromOffset(110, 26), UDim2.fromOffset(100, 41), UDim2.fromScale(2, 2)
local take = Instance.new('TextButton', scroll) take.Size, take.Position, take.Text = UDim2.fromOffset(80, 20), UDim2.fromOffset(0, 20), 'Take'
local clicks = 0
take.Activated:Connect(function() clicks += 1 note('Clicks', clicks) note('Word', box.Text) end)
local load = Instance.new('TextButton', back) load.Size, load.Position, load.Text = UDim2.fromOffset(80, 20), UDim2.fromOffset(110, 80), 'Load' load.Activated:Connect(function() note('Loaded', game:GetService('StudioService'):PromptImportFileAsync({ 'txt' }):GetBinaryContents()) end)
button('Panel', function() gui.Enabled = not gui.Enabled end) button('Never', function() end).Enabled = false
workspace:GetAttributeChangedSignal('PanelLater'):Connect(function() task.wait(1) gui.Enabled = true end)
local menu = plugin:CreatePluginMenu('things') menu:AddNewAction('b', 'Second') button('Menu', function() note('Chosen', (menu:ShowAsync() or { Text = 'nothing' }).Text) end)
button('Brief', function() local m = plugin:CreatePluginMenu('brief') m:AddNewAction('c', 'Short') workspace:GetAttributeChangedSignal('Brief'):Once(function() m:Destroy() end) note('Brief', m:ShowAsync() == nil) end)
button('Ring', function() local a, b = plugin:CreatePluginMenu('ring a', 'A'), plugin:CreatePluginMenu('ring b', 'B') a:AddMenu(b) b:AddNewAction('r', 'Round') b:AddMenu(a) note('Ring', (a:ShowAsync() or { Text = 'nothing' }).Text) a:Destroy() b:Destroy() end)
button('Two', function() local a, b = plugin:CreatePluginMenu('two a'), plugin:CreatePluginMenu('two b') a:AddNewAction('l', 'Lower') b:AddNewAction('u', 'Upper') task.spawn(function() note('Lower', (a:ShowAsync() or { Text = 'nothing' }).Text) a:Destroy() end) note('Upper', (b:ShowAsync() or { Text = 'nothing' }).Text) b:Destroy() end)
button('Same', function() local m, n = plugin:CreatePluginMenu('same'), 0 m:AddNewAction('s', 'Again') for _ = 1, 2 do task.spawn(function() m:ShowAsync() n += 1 note('Same', n) end) end end)
button('Odd', function() for i = 1, 8 do local p = plugin:CreateDockWidgetPluginGui('Odd' .. i, 'no info') p.Enabled = true task.wait() p:Destroy() end note('Odd', true) end)
button('Drag', function() take.MouseButton1Down:Once(function() plugin:StartDrag({Sender='Probe', MimeType='text/plain', Data='parcel', MouseIcon='', DragIcon='', HotSpot=Vector2.zero}) end) end)
button('Save', function() game:GetService('Selection'):Set({ workspace.Wall }) note('Saved', plugin:PromptSaveSelectionAsync('wall')) end)
button('Pick', function() note('Picked', plugin:PromptForExistingAssetId('Animation')) end)
button('Keep', function() game:GetService('Selection'):Set({workspace.Wall}) plugin:SaveSelectedToRoblox() end)
button('Steps', function() local n, w = 0, 0 local run = game:GetService('RunService') local a, b = run.Heartbeat:Connect(function() n += 1 end), run.RenderStepped:Connect(function() w += 1 end)
    task.wait(3) n, w = 0, 0 task.wait(2) a:Disconnect() b:Disconnect() note('Steps', math.min(n, w)) end)
button('Access', function()
    local files = game:GetService('StudioService'):PromptAccessFilesAsync('Read the sample', 'Files/Probe', {AccessMode=Enum.VirtualFileAccessMode.Read, Multiselect=true})
    note('Granted', files and #files or 0)
end)
for _, tool in {'Move', 'Scale', 'Rotate', 'Select'} do button('Use '..tool, function() plugin:SelectRibbonTool(Enum.RibbonTool[tool], UDim2.new()) end) end
button('Tool', function() plugin:Activate(true) local mouse = plugin:GetMouse() mouse.Button1Down:Once(function() note('Hit', mouse.Target.Name) note('Tool', plugin:GetSelectedRibbonTool().Name) plugin:Deactivate() end) end)"""


def check(good, what, *more):
    # In one piece, as several parts run beside each other. Whose account it is stays out of the log.
    text = " ".join(map(str, ("ok  " if good else "FAIL", what, *(() if good else more))))
    print(re.sub(r"(['\"]account['\"]: )\{.*?\}", r"\1...", text) + "\n", end="")
    if not good: BAD.append(what)


def changed_by(h):
    """On the Mac the engine notes what first made the place differ from its file."""
    return [f.read_text() for f in Path(h.p.args[2]).glob(f"s-{h.p.pid:x}-*/edited")]


def text_of(file):
    """Windows opens no file in the moment in which another program writes or replaces it."""
    end = time.monotonic() + 5
    while True:
        try: return file.read_text()
        except PermissionError:
            if time.monotonic() >= end: raise
            time.sleep(.01)


def settings_of(file):
    """Each Studio writes its experiment settings anew at its start, and one can be in the middle of it."""
    end = time.monotonic() + 5
    while True:
        try: data = file.read_bytes(); return data, json.loads(data)
        except (PermissionError, ValueError):
            if time.monotonic() >= end: raise
            time.sleep(.01)


class Program:
    pids = frozenset()
    given_starts = 0

    def __init__(self, exe, bundle, root, *more, idle=60, profile=None, env={}):
        port = root / "port.json"; env = dict(os.environ, **{k: str(root) for k in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP")}, **env)
        if sys.platform == "darwin": env.update(RENIUM_ISOLATE_DIR=str(root / "user"), TMPDIR=str(root))
        if profile is not None: env["RENIUM_ISOLATE_DIR"] = str(profile)
        # Studio reads Roblox's experiment settings only at its start, from what its last session left.
        # A new profile has none, so a test takes those of this computer. On the Mac all tests of a
        # bundle share them.
        ours, own = Path(os.environ.get("LOCALAPPDATA", root), EXPERIMENTS), root / "AppData/Local" / EXPERIMENTS
        if sys.platform == "darwin": own = Path(bundle, "home/Library", EXPERIMENTS)
        if ours.is_file() and not own.exists(): own.parent.mkdir(parents=True, exist_ok=True); own.write_bytes(settings_of(ours)[0])
        self.experiments = settings_of(own)[1] if own.exists() else {}
        self.n, self.early, self.root = 0, {}, root
        self.p = subprocess.Popen([str(exe), "--bundle", str(bundle), "--listen", str(port), "--idle", str(idle), "--size", "640x360", "--trace", str(root / "trace.log"), *more], env=env, cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=open(root / "stderr.txt", "w"), creationflags=HIDDEN)
        try:
            end = time.monotonic() + 30
            while not port.exists():
                if self.p.poll() is not None: sys.exit("FAIL it ended before it listened: " + (root / "stderr.txt").read_text(errors="replace")[-800:])
                if time.monotonic() >= end: raise TimeoutError("no port file after 30 s")
                time.sleep(.05)
            self.port = port; self.link = self.connect()
        except Exception:
            self.p.kill(); self.p.wait(10); raise

    def connect(self, timeout=100):
        a = json.loads(text_of(self.port)); sock =socket.create_connection(("127.0.0.1", a["port"]), 5); sock.settimeout(timeout)
        if not hasattr(self, "link"): self.socket = sock
        # The Mac's Python 3.9 forgets the answers it has read ahead when the same file is written to.
        link, out = (sock.makefile(way, encoding="utf8", newline="\n") for way in "rw")
        link.write, link.flush = out.write, out.flush; link.write(a["token"] + "\n"); return link

    def ask(self, method, /, **params):
        """Sends it. Its answer may come behind that of a later one."""
        # A driver using stdin supplies its own link without calling connect().
        if not hasattr(self.link, "pending"): self.link.pending = set()
        SEEN.update(f"{method} {k}" for k in params); SEEN.add(method); SEEN.update(f"event {k}" for e in params.get("events", []) for k in e); self.n += 1
        self.link.write(json.dumps(dict(id=self.n, method=method, params=params)) + "\n"); self.link.flush()
        self.link.pending.add(self.n); return self.n

    def answer(self, n):
        while n not in self.early:
            line = self.link.readline()
            if not line.endswith("\n"): raise RuntimeError(f"connection ended before answer {n}")
            r = json.loads(line)
            if r["id"] not in self.link.pending: raise RuntimeError(f"unexpected answer {r['id']} while waiting for {n}")
            self.link.pending.remove(r["id"]); self.early[r["id"]] = r
        r = self.early.pop(n)
        # A server that crashes while it closes leaves only this line, and in its trace where.
        if "the process crashed (0x" in str(r):
            traces = [f.read_text(errors="replace").partition("Roblox engine crashed")[2][:3000] for f in self.root.glob("trace.log*")]
            check(False, "no process of a test crashes", *filter(None, traces), r)
        for line in r.get("result", {}).get("output", []):
            # The plugin's first line can arrive with a later reply such as list_place.
            if line["text"] == "Given starts": self.given_starts += 1
            # Play can succeed even when Studio reports an error during startup.
            if line["level"] != "error": continue
            if "bytecode version mismatch" in line["text"]:
                check(False, "Studio loads its bundled scripts", line)
            if "Could not access place metadata" in line["text"]:
                check(False, "Studio can save file sync settings between tests", line)
            if line["from"] == "studio" and line["text"] == "Script that implemented this callback has been destroyed while calling callback":
                check(False, "the test plugin receives its replies before it unloads", line)
        return r

    def first_line(self):
        check(self.given_starts == 1, "a plugin's first line comes once", self.given_starts)

    def look(self):
        """Solo's Stop has taken 13 s and more on the Mac a few times. Whoever sees it next has the stacks of all its programs."""
        to = Path(self.p.args[2]).parents[1] / "test-stacks.noindex"; name = f"stop-{self.p.pid}-{int(time.time())}"
        if not to.is_dir(): return
        kept = sorted(to.glob("stop-*"), key=lambda f: f.name.split("-")[2])  # by time, 0.2 MB each
        for old in kept[:-200]: old.unlink(missing_ok=True)
        rows = [line.split(None, 2)[:2] for line in subprocess.run(["ps", "-axo", "pid=,ppid="], capture_output=True, text=True).stdout.splitlines()]
        pids = [str(self.p.pid)]
        for parent in pids: pids += [pid for pid, of in rows if of == parent]
        shutil.copy2(self.root / "trace.log", to / f"{name}.trace")
        for pid in pids: subprocess.run(["sample", pid, "1", "-mayDie", "-file", str(to / f"{name}-{pid}.txt")], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def __call__(self, method, /, **params):
        late = threading.Timer(12, self.look) if method == "stop" and sys.platform == "darwin" else None
        if late: late.start()
        try: r = self.answer(self.ask(method, **params))
        finally:
            if late: late.cancel()
        if sys.platform == "darwin" and "timed out" in r.get("error", {}).get("message", ""): self.look()
        if "error" in r: raise RuntimeError(f"{method} {str(params)[:200]}: {r['error']['message'][:600]}")
        if method == "status": self.pids |= {p["pid"] for p in r["result"].get("processes", [])}
        if method == "tools/call" and not r["result"]["isError"]:
            name = params["name"]
            SEEN.add(name)
            SEEN.update(f"{name} {k}" for k in params.get("arguments", {}))
        return r["result"]

    def leftovers(self, bundle):
        """What Studio, the servers and the players that `status` named left in the temporary folder all sessions share on the Mac."""
        names = [f"{kind}{pid}" for pid in self.pids for kind in ("RBX_STUDIO_NS-", "Roblox/ContentProvider_")]
        return [name for name in names if Path(bundle, "home/tmp", name).exists()]

    def refused(self, method, /, **params): return self.answer(self.ask(method, **params)).get("error", {}).get("message", "")

    def wait_play(self, state):
        end = time.monotonic() + 15
        while self("status")["play"] != state:
            if time.monotonic() > end: raise RuntimeError(f"play did not reach {state}")
            time.sleep(.1)


def picture(path):
    from PIL import Image
    return Image.open(path).convert("RGB")
def share(image, test): return sum(n for n, c in image.getcolors(1 << 24) if test(c)) / (image.width * image.height)
red, green = lambda c: c[0] > 180 and max(c[1:]) < 90, lambda c: c[1] > 180 and max(c[0], c[2]) < 90


def camera_keys(h):
    position = "return tostring(workspace.CurrentCamera.CFrame.Position)"
    before = h("run", code=position)["values"]
    h("input", on="edit", events=[{"key": "W", "state": "down"}, {"wait": .25}, {"key": "W", "state": "up"}])
    check(h("run", code=position)["values"] != before, "W moves the Edit camera")
    facing = "return workspace.CurrentCamera.CFrame.LookVector.X, game:GetService('UserInputService').MouseBehavior.Name"
    x, lock = h("run", code=facing)["values"]
    h("input", on="edit", events=[{"mouse": "right", "state": "down", "at": [320, 180]}, {"state": "move", "by": [90, 0]}, {"mouse": "right", "state": "up"}])
    turned, after = h("run", code=facing)["values"]
    check(abs(turned - x) > .1 and after == lock, "a right drag turns the Edit camera and releases the cursor")
    r = h("run", code="""local c = workspace.CurrentCamera
local angle = c.FieldOfView
c.DiagonalFieldOfView = math.huge
task.wait()
local ok = math.abs(c.FieldOfView - angle) < .001
if not ok then c.FieldOfView = angle end
return ok""")
    check(r["values"] == [True], "an infinite diagonal angle leaves the camera fit to draw", r)


def counters(h, root):
    """A script may hold a number of the renderer's for longer than the renderer stays, as the game menu does."""
    stats = "game:GetService('Stats')"
    # Room for what comes later takes the place of what was let go of, or the memory goes back to the system.
    fill = """for _ = 1, 12 do
    for _ = 1, 1000 do table.create(700, 0) end
    for _, class in {'Folder', 'Part', 'Frame', 'StringValue', 'Sound', 'Humanoid', 'Attachment', 'ParticleEmitter'} do for i = 1, 60 do Instance.new(class).Name = class .. i end end
    task.wait()
end """
    read = "local got = {} for name, c in _G.Held do got[name] = c:GetValue() end return got"
    h("run", on="edit", code="""local gui = Instance.new('ScreenGui', game:GetService('CoreGui'))
gui.Name = 'HeldImage'
local icon = Instance.new('ImageLabel', gui)
icon.Size, icon.Image = UDim2.fromOffset(32, 32), 'rbxasset://textures/ui/GuiImagePlaceholder.png'""")
    # On a computer with too much to do, the next request can come after the renderer went.
    for _ in range(4):
        h("capture", path=str(root / "counters.png"), width=640, height=360, linger=5, on="edit", timeout=30)
        names = h("run", on="edit", code=f"""local F = {stats}:FindFirstChild('FrameRateManager') if not F then return end
_G.Held, _G.Late = {{}}, F for _, c in F:GetChildren() do if pcall(c.GetValue, c) then _G.Held[c.Name] = c end end
_G.Held.VideoMemoryInMB.Parent = nil _G.Held.RenderThreadAverage:Destroy() return F.RenderAverage:GetValue()""")["values"]
        if names: break
    h("wait", on="edit", until=f"not {stats}:FindFirstChild('FrameRateManager')", timeout=30)
    image = h("run", on="edit", code="local g = game:GetService('CoreGui').HeldImage local seen = g.ImageLabel.IsLoaded g:Destroy() return seen")
    check(image["values"] == [True], "the first read after releasing the renderer remembers the image in the picture")
    held = h("run", on="edit", code=read)["values"][0]
    after = h("run", on="edit", code=fill + read)["values"][0]
    check(len(held) > 30 and names[0] > 0 and after == held, "counters of the renderer keep their numbers once it is gone", {k: (v, after.get(k)) for k, v in held.items() if v != after.get(k)})
    h("run", on="edit", code="_G.Held = {} for _, c in _G.Late:GetChildren() do if pcall(c.GetValue, c) then _G.Held[c.Name] = c end end _G.Late = nil")
    late = h("run", on="edit", code=fill + read)["values"][0]; h("run", on="edit", code="_G.Held = nil")
    check(len(late) > 30 and all(held[k] == v for k, v in late.items()), "so do those a script fetches only then", {k: (held[k], v) for k, v in late.items() if v != held[k]})


def screen_after_picture(h, root, on):
    """Who asks for the place of a button right behind a picture in another size clicks there."""
    h("run", on=on, code="""local gui = Instance.new('ScreenGui', game:GetService('CoreGui')) gui.Name = 'Corner'
local b = Instance.new('Frame', gui) b.AnchorPoint, b.Position, b.Size = Vector2.one, UDim2.fromScale(1, 1), UDim2.fromOffset(9, 9) task.wait(.3)""")
    look = "local v, p = workspace.CurrentCamera.ViewportSize, game:GetService('CoreGui').Corner.Frame.AbsolutePosition return v.X, v.Y, p.X, p.Y"
    before, seen = h("run", on=on, code=look)["values"], []
    for width in (240, 160) * 4: h("capture", on=on, path=str(root / "corner.png"), width=width, height=90); seen.append(h("run", on=on, code=look)["values"])
    h("run", on=on, code="game:GetService('CoreGui').Corner:Destroy()")
    check(before[:2] == [640, 360] and all(s == before for s in seen), f"a script right behind a picture in another size sees the screen as it was ({on})", before, seen)


def edit_after_save(h, root, change="cam.FieldOfView += 1", width=240):
    h("run", code=f"local cam = workspace.CurrentCamera cam:GetPropertyChangedSignal('ViewportSize'):Once(function() {change} end)")
    h("save")
    h("capture", path=str(root / "camera.png"), width=width, height=180)
    check(h("status")["unsaved"], f"a change after save is unsaved ({change})")
    h("wait", on="edit", until="workspace.CurrentCamera.ViewportSize.X == 640")


def unsaved_edits(h):
    """What a save would not write does not count as a change, and what it would write does."""
    h("run", code="""for _, name in {'Moved', 'Shown', 'Hidden'} do Instance.new('Folder', workspace).Name = name end
workspace.Hidden.Archivable = false
Instance.new('Part', workspace.Shown).Name = 'Toy'""")
    def after(code):
        h("save"); h("run", code=code); return h("status")["unsaved"]
    r = after("""local part = Instance.new('Part') part.Parent = workspace.Hidden part.Color = Color3.new(1, 0, 0) part:Destroy()
local gone = Instance.new('Part') gone.Archivable = false gone.Parent = workspace gone.Position = Vector3.one
workspace.CurrentCamera.CFrame *= CFrame.new(0, 0, 1)
game:GetService('Selection'):Set({workspace.Shown}) game:GetService('Selection'):Set({})
game:GetService('LodDataService') game:GetService('HeightmapImporterService')
return workspace.Shown.Toy.Size""")
    check(not r, "reading, the camera, services and what no save writes leave the place clean")
    # Hold up the next frame, which reports the command's changes.
    check(after("""workspace.Shown.Toy.Transparency = .5
task.defer(function() local finish = os.clock() + .25 while os.clock() < finish do end end)"""),
          "an edit is already unsaved when the command answers, even on a slow frame")
    for code in ("workspace.Shown.Toy.Parent = workspace.Hidden", "workspace.Hidden.Toy.Parent = workspace.Shown", "workspace.Shown.Toy.Parent = workspace.Moved",
                 "workspace.Moved.Toy.Parent = game:GetService('CoreGui')", "game:GetService('CoreGui').Toy.Parent = workspace.Moved",
                 "workspace.Hidden.Archivable = true", "workspace.Moved.Toy:SetAttribute('Edited', 1)", "workspace.Moved.Toy.Color = Color3.new(0, 1, 0)",
                 "workspace.Moved.Toy:Destroy()", "workspace.Shown:Destroy() workspace.Hidden:Destroy() workspace.Moved:Destroy()"):
        check(after(code), f"unsaved after {code}")


def saved_with_change(h, place):
    """Studio copies a big place a while after it was asked to save. What changed until then is in the file and is saved."""
    h("run", code="""local many = Instance.new('Folder', workspace) many.Name = 'Many'
for i = 1, 15000 do local p = Instance.new('Part') p.Anchored = true p.Position = Vector3.new(i % 200, 5, i // 200) p.Parent = many if i % 5000 == 0 then task.wait() end end
Instance.new('StringValue', many).Name = 'Late'""", timeout=60)
    h("save", timeout=60); wrong = []
    for i, wait in enumerate((0, .01, .03, .06, .1, .2, .4, .8)):
        h("run", code=f"task.delay({wait}, function() workspace.Many.Late.Value = 'late-{i}' end)"); h("save", timeout=60)
        h("wait", on="edit", until=f"workspace.Many.Late.Value == 'late-{i}'"); there = f">late-{i}<" in place.read_text("utf8")
        if h("status")["unsaved"] == there: wrong.append((wait, there))
    check(not wrong, "a change during a save is unsaved only if the file lacks it", wrong)
    h("run", code="workspace.Many:Destroy()"); h("save", timeout=60)


def no_server_place(h, file):
    """Studio cannot write the place of a test's server, as a folder stands there. Play tells it at once and leaves nothing behind."""
    file.unlink(missing_ok=True); file.mkdir(); (file / "x").touch()
    try:
        for _ in range(2):
            at = time.monotonic(); error = h.refused("play", mode="server", clients=1, timeout=60); s = h("status")
            check(file.name in error and time.monotonic() - at < 30 and s["play"] == "Stopped" and [p["name"] for p in s["processes"]] == ["edit"], "a test whose server has no place ends with the reason", error, s)
    finally: (file / "x").unlink(); file.rmdir()
    # Keep one test's file, cancel its start and try that file in the next test.
    def take(n, start=lambda: h.ask("play", mode="server", clients=1, timeout=90), **options):
        h("run", code=f"workspace:SetAttribute('Trial', {n})")
        folder = h.port.resolve().parent / f"trial {n}"; folder.mkdir()
        ready = h("prepare", testCopy=str(folder), **options)
        check(ready.get("testCopy") and (options.get("mode") != "solo" or ready.get("soloTestCopy")), "the editor agreed to wait for the test copy")
        if n == 2:  # The copy is for the next test with a server.
            if sys.platform == "darwin":
                h("run", code="""local t = game:GetService('StudioTestService')
t:GetPropertyChangedSignal('EditModeActive'):Once(function()
    local _, why = pcall(t.ExecuteMultiplayerTestAsync, t, 0, 0)
    workspace:SetAttribute('BesideRun', tostring(why))
end)""")
            h("play", mode="run"); h("stop")
            if sys.platform == "darwin":
                why = h("run", code="return workspace:GetAttribute('BesideRun')")["values"]
                check("in progress" in str(why), "a script cannot start a server as Run leaves Edit", why)
        start = start()
        place = folder / "place.rbxl"; end = time.monotonic() + 30
        while not place.exists() and time.monotonic() < end: time.sleep(.01)
        return start, place.rename(folder / "taken.rbxl")

    start, first = take(1); (first.parent / "error").touch()
    check("error" in h.answer(start) and h("status")["play"] == "Stopped", "cancelling the copy prevents a test of the unmodified place")
    start, _ = take(3); own, h.link = h.link, h.connect(); at = time.monotonic(); h("stop", timeout=30); took = time.monotonic() - at; h.link.close(); h.link = own
    check("stopped the test" in str(h.answer(start).get("error")) and took < 10 and h("status")["play"] == "Stopped", "stop does not wait for whoever changes the test copy", took)
    take(4, lambda: h("run", code="task.spawn(function() pcall(function() game:GetService('StudioTestService'):ExecuteMultiplayerTestAsync(1, {}) end) end)"), mode="server", clients=1)
    if sys.platform == "darwin":
        for mode in ("run", "solo"):
            check("already running" in h.refused("play", mode=mode, timeout=5), f"{mode} cannot start while a script's server waits for its copy")
    at = time.monotonic(); h.answer(h.ask("stop", timeout=30)); took = time.monotonic() - at; check(took < 10, "stop does not wait for a scripted test's copy", took)
    start, second = take(2); first.rename(second.parent / "ready.rbxl")
    check("result" in h.answer(start), "a server test starts again afterwards")
    code = "return workspace:GetAttribute('Trial')"
    check(h("run", on="server", code=code + ", game:GetService('RunService'):IsServer()")["values"] == [1, True], "the server opened the returned copy")
    h("stop", timeout=60)
    check(h("run", code=code)["values"] == [2], "Edit kept the latest change")
    def solo(): return h.ask("play", mode="solo", timeout=90)
    start, earlier = take(5, solo, mode="solo"); (earlier.parent / "error").touch()
    check("error" in h.answer(start) and h("status")["play"] == "Stopped", "cancelling the Solo copy refuses Play")
    start, later = take(6, solo, mode="solo"); earlier.rename(later.parent / "ready.rbxl")
    check("result" in h.answer(start) and len(h("status")["processes"]) == 1
          and all(h("run", on=side, code=code)["values"] == [5] for side in ("server", "client")),
          "both sides of ordinary Play use the returned copy in one process")
    h("stop", timeout=60)
    check(h("run", code=code)["values"] == [6], "the Solo copy left Edit alone")


class Way:
    """A proxy as the only way to the internet, which the test can cut. What renews the sign-in goes past it.
    `shut` is the one server that it doesn't let through, `turned` how often it was asked for that one, and `down` names those that the computer's own line failed to reach."""
    def __init__(self):
        self.gone, self.shut, self.turned, self.down, self.ends = False, "", 0, set(), []; self.door = socket.create_server(("127.0.0.1", 0)); at = "http://127.0.0.1:%d" % self.door.getsockname()[1]
        self.env = dict(http_proxy=at, HTTPS_PROXY=at, NO_PROXY="localhost,127.0.0.1,auth.roblox.com,www.roblox.com,apis.roblox.com")
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True: threading.Thread(target=self.one, args=(self.door.accept()[0],), daemon=True).start()

    def one(self, a):
        with a:
            head = b""
            while not self.gone and b"\r\n\r\n" not in head:
                if not (more := a.recv(4096)): return
                head += more
            if self.gone: return
            if head.startswith(b"GET http://far.test/"): return a.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nhere")
            host, port = head.split()[1].decode().rsplit(":", 1)
            if host == self.shut: self.turned += 1; return
            began = time.monotonic()
            try: b = socket.create_connection((host, int(port)), 10)
            except OSError: self.down.add(host); return
            if time.monotonic() - began > 2: self.down.add(host)  # It tries one address of a server after the other.
            with b:
                b.settimeout(None); self.ends += a, b; a.sendall(b"HTTP/1.1 200 OK\r\n\r\n")
                other = threading.Thread(target=self.carry, args=(b, a), daemon=True); other.start(); self.carry(a, b); other.join()

    def carry(self, a, b):
        try:
            while more := a.recv(65536): b.sendall(more)
        except OSError: pass
        self.close(a, b)

    def close(self, *ends):
        for s in ends:
            try: s.shutdown(socket.SHUT_RDWR)
            except OSError: pass

    def cut(self): self.gone = True; self.close(*self.ends)


def lost_line(h, root, way, user=1):
    """What is asked for while nothing can be reached comes once the line is back, and whoever drives Studio is told."""
    trace = root / "trace.log"; before = trace.stat().st_size
    way.down.clear(); way.cut(); began = time.monotonic(); solo = h("play", mode="solo", timeout=60), h("stop"); took = time.monotonic() - began
    check(took < 15, "Solo starts and stops while nothing can be reached", took, solo)
    made = h("run", code="""game:GetService('HttpService').HttpEnabled = true
local g = Instance.new('ScreenGui', game:GetService('CoreGui')) g.Name = 'Far'
local i = Instance.new('ImageLabel', g) i.Size, i.Image = UDim2.fromScale(1, 1), 'rbxthumb://type=AvatarHeadShot&id=%d&w=150&h=150'""" % user)
    shot = h.ask("capture", path=str(root / "far.png"), width=160, height=160, on="edit", timeout=60); time.sleep(1)
    web = h.ask("run", on="edit", code="return game:GetService('HttpService'):GetAsync('http://far.test/')", timeout=60); time.sleep(6)
    with trace.open("rb") as f: f.seek(before); aside = re.findall(r"web: (\S+) answers while \d+ others", f.read().decode(errors="replace"))
    way.gone, back = False, time.monotonic(); shot, web = h.answer(shot), h.answer(web); took = time.monotonic() - back
    seen = h("run", code="local g = game:GetService('CoreGui').Far local seen = g.ImageLabel.IsLoaded g:Destroy() game:GetService('HttpService').HttpEnabled = false return seen")
    got = shot.get("result", {}).get("loaded"), web.get("result", {}).get("values"), seen["values"]
    came = got == (True, ["here"], [True]) and shot["result"]["ms"] > 6000 and took < 10
    said = [o["text"] for r in (*solo, made, shot.get("result", {}), web.get("result", {}), seen) for o in r.get("output", []) if "onnection" in o["text"]]
    told = [t[:14] for t in said] == ["No connection ", "The connection"]
    # What the computer's own line can't reach says nothing against Studio, and nothing for it. Nor does a
    # line that isn't lost to Studio, as one of the servers past the proxy answered once the others were gone.
    if (way.down or aside) and not (came and told):
        if user < 3:
            # Once Studio has seen that in a session, it hardly ever loses the whole line there again.
            if user > 1: ended(h)
            own = root / f"line{user + 1}"; own.mkdir(); place = own / "place.rbxlx"; place.write_text('<roblox version="4"></roblox>')
            way = Way(); h = Program(h.p.args[0], h.p.args[2], own, "--no-plugins", env=way.env)
            try: h("open", path=str(place), timeout=90); return lost_line(h, own, way, user + 1)
            finally: ended(h)
        return print(f"NOT CHECKED how a lost line comes back: three times the computer's own line failed, last to {sorted(way.down)}, or a server past the proxy answered, last {aside}", took, shot, web, seen, said, "\n", end="")
    check(came, "a picture and a web call wait for the line and go on once it is back", took, shot, web, seen)
    check(told, "a lost line and its return are told once each", said)


def sharers(retry):
    """Three different Studio requests for one download."""
    first, by = 1_000_000 + time.time_ns() % 90_000_000, {}; ids = ",".join(str(first + i) for i in range(100))
    try:
        with urllib.request.urlopen(f"https://thumbnails.roblox.com/v1/users/avatar-headshot?userIds={ids}&size=150x150&format=Png", timeout=10) as r:
            for one in json.load(r)["data"]:
                if one["state"] == "Completed": by.setdefault(one["imageUrl"], []).append(one["targetId"])
    except OSError as e: print("Roblox didn't say which users share a headshot, so there is only one:", e)
    groups = sorted(by.values(), key=len)
    if not retry:
        for group in groups:
            if len(group) >= 3: return group[:3]
    # Studio can have every common headshot on disk. A rare one with leading
    # zeros has three different content IDs but the same image on the CDN.
    user = groups[0][0] if groups else first
    return [user, f"0{user}", f"00{user}"]


def one_server_away(h, root, way, more=4):
    """A picture doesn't wait for the files of a server that alone can't be reached. They come once it can be."""
    way.shut, way.turned = "tr.rbxcdn.com", 0; way.down.clear(); way.cut(); way.gone = False; users = sharers(more < 4)
    h("run", code="""local g = Instance.new('ScreenGui', game:GetService('CoreGui')) g.Name = 'Far'
for _, id in {%s} do local i = Instance.new('ImageLabel', g) i.Size, i.Image = UDim2.fromScale(1, 1), `rbxthumb://type=AvatarHeadShot&id={id}&w=150&h=150` end""" % ", ".join(map(json.dumps, users)))
    def shot(name, other=False):
        began = time.monotonic(); picture = h.ask("capture", path=str(root / f"{name}.png"), width=160, height=160, on="edit", timeout=60)
        # Only the answer of another server shows that it isn't the line, and Studio itself may ask none for long.
        # It remembers a group that it has asked for. That there is none with the number is an answer too.
        if other: time.sleep(3); h("run", code="pcall(function() game:GetService('GroupService'):GetGroupInfoAsync(%d) end)" % users[0], timeout=30)
        return h.answer(picture)["result"]["loaded"], round(time.monotonic() - began, 1)
    def seen(): return h("run", code="local seen = {} for _, i in game:GetService('CoreGui').Far:GetChildren() do table.insert(seen, i.IsLoaded) end return unpack(seen)")["values"]
    def gone(): h("run", code="game:GetService('CoreGui').Far:Destroy()")
    without = shot("without", other=True), shot("without again"); had = seen(); way.shut = ""
    # Studio still has some from earlier runs, and many users share one. It shows that at once, also where it asks the server for something else.
    if all(had) or not way.turned:
        gone()
        if more: return one_server_away(h, root, way, more - 1)
        return print("NOT CHECKED how one server that is away holds up pictures: requests blocked", way.turned, "images loaded", had, without, "\n", end="")
    back = time.monotonic(); then = shot("with")
    # Studio asks for them again within two seconds. A picture until then goes without them.
    while not then[0] and time.monotonic() - back < 10: time.sleep(.2); then = shot("with")
    then = then[0], round(time.monotonic() - back, 1)
    all_of = seen(); gone()
    soon, came = [w[0] for w in without] == [False, False] and without[0][1] < 20 and without[1][1] < 5, then[0] and then[1] < 10 and all_of == [True] * len(users)
    # A picture rightly waits for a server that the computer's own line can't reach either.
    if way.down and not (soon and came):
        if more > 2: return one_server_away(h, root, way, more - 1)
        return print("NOT CHECKED how one server that is away holds up pictures: the computer's own line failed to reach", ", ".join(sorted(way.down)), without, then, "\n", end="")
    check(soon, "a picture doesn't wait for the files of one server that can't be reached", without)
    check(came, "the files of a server that was away come once it can be reached", then, all_of, users)


def as_text(h, place):
    """Each object of a place saved as text is inside its parent, with its values and whom it points to."""
    h("run", code="""local f, up = Instance.new('Folder'), nil f.Name = 'As text'
local first = Instance.new('ObjectValue', f) up = Instance.new('Model', f)
for i = 1, 3 do up = Instance.new('Model', up) up.Name = 'Deep' .. i Instance.new('Folder', up).Name = 'Beside' end
local s = Instance.new('StringValue', up) s.Value = [[a <b> & "c" é]] first.Value = s f.Parent = workspace""")
    h("save"); name = lambda i: i.findtext("Properties/string[@name='Name']"); inside = lambda i: [name(c) for c in i.findall("Item")]
    f = next(i for i in ElementTree.parse(place).iter("Item") if name(i) == "As text"); first, i = f.findall("Item"); seen = [inside(f), inside(i)]
    for _ in range(3): i = i.findall("Item")[-1]; seen.append(inside(i))
    s = i.findall("Item")[-1]
    check(seen == [["Value", "Model"], ["Deep1"], ["Beside", "Deep2"], ["Beside", "Deep3"], ["Beside", "Value"]] and first.findtext("Properties/Ref[@name='Value']") == s.get("referent")
        and s.findtext("Properties/string[@name='Value']").encode("latin1").decode("utf8") == 'a <b> & "c" é', "a place saved as text has every object in its place", seen, ElementTree.tostring(s))
    h("run", code="""workspace['As text']:Destroy()
local f = Instance.new('Folder') f.Name = 'Deep' local first, up = Instance.new('ObjectValue', f), f
for _ = 1, 700 do up = Instance.new('Folder', up) end first.Value = up f.Parent = workspace""")
    h("save"); i = f = next(i for i in ElementTree.parse(place).iter("Item") if name(i) == "Deep"); deep = 0
    while (down := i.find("Item[@class='Folder']")) is not None: i, deep = down, deep + 1
    check(deep == 700 and f.findtext("Item[@class='ObjectValue']/Properties/Ref[@name='Value']") == i.get("referent"), "a place saved as text keeps 700 folders inside one another", deep)
    h("run", code="workspace.Deep:Destroy()"); h("save")


def not_on_roblox(h):
    for half in (dict(placeId=1), dict(universeId=1)): check("go together" in h.refused("publish", **half), "a place is published only to one that both numbers name", half)
    check("not on Roblox" in h.refused("publish", live=False, timeout=5), "a local place is not on Roblox, so publish asks where to")
    check("not on Roblox" in h.refused("teamCreate", on=True, timeout=5), "Team Create needs a place on Roblox")


def outside_edit(h, file):
    h("run", code="workspace:SetAttribute('Synced', true)"); os.utime(file)
    h("save"); again = file.with_name("again"); shutil.copyfile(file, again); os.replace(again, file)
    h("run", code="workspace:SetAttribute('Synced', nil)"); h("save")
    check(not h("status")["unsaved"], "a sync client that gives the file another date or writes it again as it was stops no save")
    done = threading.Event()
    def dates():
        while not done.wait(.02):
            with contextlib.suppress(OSError): os.utime(file)
    synced = threading.Thread(target=dates, daemon=True); synced.start()
    try:
        for i in range(3): h("run", code=f"workspace:SetAttribute('Synced', {i})"); h("save")
    finally: done.set(); synced.join()
    check(not h("status")["unsaved"], "nor does one that does so during the save and right after it")
    h("run", code="workspace:SetAttribute('Edited', true)")
    outside = file.read_bytes() + b"\n"
    file.write_bytes(outside)
    check("changed on disk" in h.refused("save") and h("status")["unsaved"] and file.read_bytes() == outside, "save keeps another editor's changes and our unsaved work")
    alias = file.with_name(file.stem.upper() + file.suffix)
    if alias.exists() and alias.samefile(file):
        check("changed on disk" in h.refused("save", path=str(alias)) and file.read_bytes() == outside, "Save As protects outside edits under a different Unicode case")
    file.unlink(); h("save"); check(file.is_file() and not h("status")["unsaved"], "a place whose file somebody deleted is saved there again")
    if sys.platform == "darwin":
        link = file.with_name("link" + file.suffix); link.symlink_to(file); old = file.stat().st_ino; h("save", path=str(link))
        check(link.is_symlink() and file.stat().st_ino != old, "a save through a link writes the file behind it"); h("save", path=str(file)); link.unlink()


def saved_place(h, studio, place):
    note = h("save_place", studio_id=studio, notes="Local file")
    check(note["status"] == "NotNeeded" and note["location"] == "LocalFile" and not note["notesSaved"],
          "asking for notes cannot turn a clean local file into a cloud save")
    doc = ElementTree.parse(place)
    check(doc.find("./Item[@class='LodDataService']") is not None, "a save before the first picture includes LodDataService")
    # With Lighting omitted, ordinary Studio converts it on Mac but leaves it alone on Windows and Wine.
    brightness = float(doc.findtext("./Item[@class='Lighting']/Properties/*[@name='Brightness']", "0"))
    effects = sorted(i.get("class") for i in doc.findall("./Item[@class='Lighting']/Item"))
    expected = (1.981, ["BloomEffect", "ColorGradingEffect"]) if sys.platform == "darwin" else (1, [])
    check((round(brightness, 3), effects) == expected, "Lighting in a place that omitted it", brightness, effects)


def edit_services(h):
    r = h("run", code="""for _, name in {
    "Lighting", "VideoScreenCaptureService", "TextBoxService", "DraftsService", "TestService",
    "ControllerService", "MeshContentProvider", "SolidModelContentProvider", "HSRDataContentProvider",
    "AnimationFromVideoCreatorService", "EncodingService", "GroupService", "HeightmapImporterService", "InstanceExtensionsService",
    "PluginManagementService", "RemoteCommandService", "SerializationService", "UGCValidationService",
    "UserService", "VirtualInputManager", "VisualizationModeService",
} do
    if not game:FindService(name) then return name end
end return true""")
    check(r["values"] == [True], "Edit services exist before the first frame", r["values"])


def first_service(h, name):
    hits = h("run", code=f"""local n = 0
local c = game.ServiceAdded:Connect(function(s) if s.ClassName == '{name}' then n += 1 end end)
game:GetService('{name}')
game:GetService('{name}')
task.wait()
c:Disconnect()
return n""")["values"]
    check(hits == [1], f"first use of {name} fires ServiceAdded once", hits)


def recordings(h):
    before = h("status").get("changed_at", 0)
    h("run", code="game.ServerStorage:SetAttribute('RecordingTest', true) game:GetService('ChangeHistoryService'):SetWaypoint('made')")
    check(h("status").get("changed_at", 0) > before, "an attribute advances the edit time even when the place is already unsaved")
    r = h("run", code="""local h = game:GetService('ChangeHistoryService')
task.wait()
local values = {}
for _, how in {'Cancel', 'Commit', 'Cancel'} do
    local id = h:TryBeginRecording('test')
    game.ServerStorage:SetAttribute('RecordingTest', #values)
    h:FinishRecording(id, Enum.FinishRecordingOperation[how])
    table.insert(values, game.ServerStorage:GetAttribute('RecordingTest'))
    task.wait()
end
game.ServerStorage:SetAttribute('RecordingTest', nil)
return values, h:GetCanUndo(), (h:GetCanRedo())""")
    check(r["values"] == [[True, 1, 1], False, False], "a plugin can cancel one edit after another and no undo or redo step remains", r)
    r = h("run", code="""local h = game:GetService('ChangeHistoryService')
h:SetEnabled(false) h:SetEnabled(true)
game.ServerStorage:SetAttribute('RecordingTest', 1) h:SetWaypoint('one')
game.ServerStorage:SetAttribute('RecordingTest', 2) h:SetWaypoint('two')
for i = 1, 5 do task.wait() end
h:Undo() local value = game.ServerStorage:GetAttribute('RecordingTest')
h:SetEnabled(false) h:ResetWaypoints()
game.ServerStorage:SetAttribute('RecordingTest', nil)
return value, h:GetCanUndo()""")
    check(r["values"] == [1, False], "the steps of a history that a script switches on stay until it is done", r)
    h("run", code="game:GetService('ChangeHistoryService').OnRecordingFinished:Once(function(name, _, _, how, more) _G.Heard = `{name} {how.Name} {typeof(more)}` end)")
    heard = h("run", code="task.wait() local heard = _G.Heard _G.Heard = nil return heard")["values"]
    check(heard == ["Command Bar Run Commit table"], "a plugin hears of a command as of one from Studio's command bar", heard)


def forgotten_history(h):
    """A script that hears of a change can give up the history while Studio still plays the step with that change. Studio freed the step and crashed."""
    r = h("run", code="""local h = game:GetService('ChangeHistoryService')
task.wait()
h:SetEnabled(false) h:SetEnabled(true)
local p, left = Instance.new('Part', workspace), {}
local function steps() h:SetWaypoint('made') for i = 1, 3 do p.Transparency = i / 10 h:SetWaypoint('step') end end
local function forget() p.Changed:Once(function() h:ResetWaypoints() end) end
local function see() table.insert(left, `{math.round(p.Transparency * 10)} {h:GetCanUndo()} {h:GetCanRedo()}`) end
steps() forget() h:Undo() see()
steps() h:Undo() forget() h:Redo() see()
steps() local id = h:TryBeginRecording('mine') p.Transparency = .9 forget() h:FinishRecording(id, Enum.FinishRecordingOperation.Cancel) see()
p:Destroy()
h:SetEnabled(false) h:ResetWaypoints()
return left""")
    check(r["values"] == [["2 false false", "3 false false", "3 false false"]], "a script gives up the history in the middle of an undo, a redo and a recording that is cancelled", r)


def edit_that_runs(h):
    """A plugin can run the edited place itself. Studio then looked in its undo history for where each part was, and crashed as headless keeps none."""
    r = h("run", code="""local run, h = game:GetService('RunService'), game:GetService('ChangeHistoryService')
local p = Instance.new('Part', workspace)
p.Anchored = true
run:Run()
local runs = run:IsRunning()
p.Position += Vector3.yAxis
h:SetWaypoint('moved')
run:Pause() run:Run() run:Stop()
p:Destroy()
return runs, run:IsRunning(), run:IsEdit(), h:GetCanUndo()""")
    check(r["values"] == [True, False, True, False], "a script can run and stop the edited place itself", r)
    h("run", code="game:GetService('RunService'):Run()"); t = time.monotonic(); e = h.refused("play", mode="solo", timeout=60); t = time.monotonic() - t
    r = h("run", on="edit", code="local r = game:GetService('RunService') local was = r:IsRunning() r:Stop() return was, r:IsRunning()")
    check("edited place itself" in e and t < 20 and r["values"] == [True, False], "a test is refused while a script runs the edited place itself, and the place stays in reach", e, t, r)
    t = time.monotonic(); r = h("run", on="edit", timeout=20, code="""local run = game:GetService('RunService')
run:Run() task.wait(.2)
local _, why = pcall(function() return game:GetService('StudioTestService'):ExecuteRunModeAsync({}) end)
local runs = run:IsRunning() run:Stop()
return why, runs""")
    e = h.refused("stop", timeout=20); t = time.monotonic() - t
    check(r["values"] == ["Failed to start the test because a previous one is still in progress.", True] and "no test session is running" in e and t < 10,
          "so is the test that a script asks for then, and Stop knows at once that there is none", r, e, t)


def private_mb(h, on="edit"):
    return next(p["private_mb"] for p in h("status")["processes"] if p["name"] == on)


def back_at_rest(h, before, what, on="edit"):
    end = time.monotonic() + 40
    while (now := private_mb(h, on)) > before + 50 and time.monotonic() < end: time.sleep(.1)
    check(now <= before + 50, what, before, now)


def script_calls(h):
    # Each ended the engine: a callback asked without arguments, a service only Roblox's staff can use, a move of a part outside the world, and a step of a world that is gone.
    r = h("run", on="edit", code="""local chat, kind, got = game:GetService('Chat'), Enum.ChatCallbackType.OnCreatingChatWindow, {}
chat:RegisterChatCallback(kind, function(...) table.insert(got, select('#', ...)) return {Size = 17} end)
return chat:InvokeChatCallback(kind).Size, chat:InvokeChatCallback(kind, nil).Size, chat:InvokeChatCallback(kind, 1, 'b', workspace).Size, got""")["values"]
    check(r == [17, 17, 17, [0, 1, 3]], "a chat callback gets as many arguments as a script gives, also none", r)
    r = h("run", on="edit", code="local s = game:GetService('PatchBundlerFileWatch') task.wait(.1) return s.ClassName, s == game:GetService('PatchBundlerFileWatch')")["values"]
    check(r == ["PatchBundlerFileWatch", True], "a script can ask for a service that only Roblox's staff can use", r)
    r = h("run", on="edit", code="return game:GetService('IncrementalPatchBuilder').SerializePatch")["values"]
    check(r == [True], "a script can ask for the builder of Roblox's own patches, which each later save and test looks at", r)
    r = h("run", on="edit", code="""local S, out = game:GetService('SerializationService'), {}
for _, place in {16, 20} do for _, count in {2, 0x10000000} do
    local b = S:SerializeInstancesAsync({Instance.new('Folder')}) buffer.writeu32(b, place, count)
    local t = os.clock() local ok, e = pcall(S.DeserializeInstancesAsync, S, b) table.insert(out, {ok, tostring(e), os.clock() - t < 1})
end end
return out""", timeout=60)["values"][0]
    check(all(quick for _, _, quick in r) and all("exceeds maximum" in r[i][1] for i in (1, 3)), "a damaged model cannot have Studio make room for millions of objects", r)
    # Studio goes through all of these by calls in calls, until its stack was full.
    r = h("run", on="edit", code="""local S, top, low = game:GetService('SerializationService'), Instance.new('Folder'), nil low = top
local function last(o) while o:FindFirstChildOfClass('Folder') do o = o:FindFirstChildOfClass('Folder') end return o end
for _ = 1, 10 do local more = top:Clone() more.Parent = low low = last(more) end
local more = top:Clone() local _, why = pcall(function() more.Parent = low end) more:Destroy()
top.Parent = workspace top.Parent = game:GetService('ReplicatedStorage')
local again = S:DeserializeInstancesAsync(S:SerializeInstancesAsync({top}))[1] local n = #again:GetDescendants() again:Destroy()
local low, more = last(top), 0 while pcall(function() low = Instance.new('Folder', low) end) do more += 1 end
top:Destroy() return n, more, why""", timeout=60)["values"]
    check(r[0] == 1023 and r[1] == 974 and "2000 objects" in r[2], "objects can lie 2,000 deep in one another, and a script gets an error for more", r)
    r = h("run", on="edit", code="""local function nest() local top = SharedTable.new({}) local at = top for _ = 1, 20000 do local new = SharedTable.new({}) at.a = new at = new end return top end
local held = SharedTable.cloneAndFreeze(nest(), true) task.wait(.1) held = nil task.wait(.1)
local p, out = Instance.new('Part', workspace), {} for _, n in {2, 700, 20000} do local ok, r = pcall(workspace.QueryDescendants, workspace, (':not('):rep(n) .. 'Part' .. (')'):rep(n)) table.insert(out, ok and table.find(r, p) ~= nil or not ok and r) end p:Destroy() return out""", timeout=60)["values"][0]
    check(r[:2] == [True, True] and "inside one another" in str(r[2]), "shared tables and selectors in one another do not fill the stack", r)
    r = h("run", on="edit", code="""local out = {}
for _, gone in {function(d) d.Parent = nil end, function(d) d.Enabled = false end, function(d) d:Destroy() end, function(d) d.Parent:Destroy() end} do
    local g, d, n = Instance.new('ScreenGui', game:GetService('StarterGui')), Instance.new('UIDragDetector'), 0
    local box, other = Instance.new('Frame', g), Instance.new('Frame', g) other.Rotation = 30 d.Parent = box d.ReferenceUIInstance = other task.wait()
    d.Changed:Connect(function() n += 1 if n == 1 then gone(d) end end) for i = 1, 3 do d.DragRotation = i * 9 task.wait() end
    table.insert(out, n > 0) g:Destroy() d:Destroy()
end return out""")["values"][0]
    check(r == [True] * 4, "a script that hears of a UIDragDetector's move can take away what it moves", r)
    r = h("run", on="edit", code="""local S, out = game:GetService('GuiService'), {}
for _, gone in {function(b) b.Parent = nil end, function(b) b:Destroy() end} do for _, last in {8, 14, 20} do
    local g, f, all, n = Instance.new('ScreenGui', game:GetService('StarterGui')), Instance.new('Frame'), {}, 0 f.Size = UDim2.fromOffset(300, 300) f.Parent = g
    for i = 1, 6 do local b = Instance.new('TextButton') b.Size = UDim2.fromScale(1, .1) b.Position = UDim2.fromScale(0, i / 8) b.Parent = f all[i] = b end task.wait()
    for i, b in all do b:GetPropertyChangedSignal('AbsolutePosition'):Connect(function()
        n += 1 if n ~= last then f.Position += UDim2.fromOffset(n < 60 and 1 or 0, 0) return end
        for k, x in all do if k ~= i then gone(x) end end
    end) end
    f.Position = UDim2.fromOffset(40, 40) pcall(S.Select, S, g) task.wait() S.SelectedObject = nil table.insert(out, n >= last) g:Destroy() for _, x in all do x:Destroy() end
end end return out""", timeout=30)["values"][0]
    check(r == [True] * 6, "a script that hears how an interface is laid out can take away what a gamepad could select", r)
    r = h("run", on="edit", code="""local out, mode = {}, Enum.IKCollisionsMode.NoCollisions
for i, parent in {false, workspace, workspace} do
    local p = Instance.new('Part') p.Anchored = i == 2 p.Parent = parent or nil p.Position = Vector3.new(0, 500, 0)
    workspace:IKMoveTo(p, CFrame.new(0, 501, 0), 1, 1, mode) table.insert(out, math.round(p.Position.Y)) p:Destroy()
end
return out""")["values"][0]
    check(r == [500, 500, 501], "IKMoveTo moves a loose part in the world and leaves others where they are", r)
    moved_rigs(h, "edit")
    r = h("run", on="edit", code="""local w, p = Instance.new('WorldModel', workspace), Instance.new('Part') p.Parent = w
for _ = 1, 10 do w:StepPhysics(1 / 60, {p}) end w:Destroy() task.wait(.2) return workspace:FindFirstChild('WorldModel') == nil""")["values"]
    check(r == [True], "a WorldModel can leave the place before the physics steps asked of it", r)
    r = h("run", on="edit", code="""for i = 1, 90 do
    local ps = {} for k = 1, 20 do ps[k] = Instance.new('Part') ps[k].Position = Vector3.new(k * 5, 600, 0) ps[k].Parent = workspace end
    workspace:StepPhysics(1 / 60, ps) for k, p in ps do if i % 2 == 0 then p:Destroy() else p.Parent = nil end end
    if i % 3 == 0 then task.wait() end
end
local p = Instance.new('Part') p.Position = Vector3.new(0, 600, 0) p.Parent = workspace workspace:StepPhysics(1, {p})
for _ = 1, 200 do task.wait() if p.Position.Y < 599 then break end end
local fell = p.Position.Y < 599 p:Destroy() return fell""")["values"]
    check(r == [True], "parts can leave the place before the physics steps asked of them, and later ones still fall", r)
    r = h("run", on="edit", code="""local A, made = game:GetService('AssetService'), 0
for _, odd in {Vector3.new(0/0, 0/0, 0/0), Vector3.new(0/0, 0, 0)} do for i = 1, 6 do
    local mesh, all, r = A:CreateEditableMesh(), {}, Random.new(i)
    for k = 1, 60 do all[k] = mesh:AddVertex(if k % 9 == 0 then odd else r:NextUnitVector()) end
    for k = 1, 40 do pcall(mesh.AddTriangle, mesh, all[r:NextInteger(1, 8)], all[r:NextInteger(10, 17)], all[r:NextInteger(19, 26)]) end
    A:CreateMeshPartAsync(Content.fromObject(mesh), {CollisionFidelity = Enum.CollisionFidelity.PreciseConvexDecomposition}):Destroy() made += 1
end end
return made""", timeout=30)["values"]
    check(r == [12], "a part can be made from a mesh with points that are no numbers", r)
    solids(h)
    destroyed_copies(h, "edit")


def solids(h):
    """Ordinary Studio closes at both: a mesh that changes while a union reads it, and solids without any normals."""
    r = h("run", on="edit", code="""local A, G, other, n, made = game:GetService('AssetService'), game:GetService('GeometryService'), Instance.new('Part'), 40, 0
other.Size = Vector3.one * 8
for _ = 1, 10 do
    local mesh, at, done = A:CreateEditableMesh(), {}, false
    for i = 0, n * n - 1 do
        local u, v = i // n / n * 2 * math.pi, i % n / n * 2 * math.pi local far = 6 + 2 * math.cos(v)
        at[i] = mesh:AddVertex(Vector3.new(far * math.cos(u), 2 * math.sin(v), far * math.sin(u)))
    end
    for i = 0, n * n - 1 do
        local a, b, c, d = at[i], at[i // n * n + (i + 1) % n], at[(i + n) % (n * n)], at[(i // n + 1) % n * n + (i + 1) % n]
        mesh:AddTriangle(a, b, c) mesh:AddTriangle(b, d, c)
    end
    local part = A:CreateMeshPartAsync(Content.fromObject(mesh))
    task.spawn(function() if pcall(G.UnionAsync, G, part, {other}) then made += 1 end done = true end)
    for _ = 1, 20 do
        for _, face in mesh:GetFaces() do mesh:RemoveFace(face) end mesh:RemoveUnused()
        for i = 1, 50 do mesh:AddTriangle(mesh:AddVertex(Vector3.xAxis * i), mesh:AddVertex(Vector3.yAxis * i), mesh:AddVertex(Vector3.zAxis * i)) end
    end
    while not done do task.wait() end
end
return made""", timeout=30)["values"]
    check(r == [10], "a union has a mesh as it was when it was asked for, whatever a script makes of it meanwhile", r)
    r = h("run", on="edit", code="""local function part(at)
    local p = Instance.new('Part') p.Size = Vector3.one * 4 p.Position = Vector3.one * at p.Parent = workspace return p
end
local function solid()
    local mesh, at = game:GetService('AssetService'):CreateEditableMesh(), {}
    for x = 0, 1 do for y = 0, 1 do for z = 0, 1 do table.insert(at, mesh:AddVertex(Vector3.new(x, y, z) * 2)) end end end
    for _, t in {{1, 2, 4}, {1, 4, 3}, {5, 7, 8}, {5, 8, 6}, {1, 5, 6}, {1, 6, 2}, {3, 4, 8}, {3, 8, 7}, {1, 3, 7}, {1, 7, 5}, {2, 6, 8}, {2, 8, 4}} do mesh:AddTriangle(at[t[1]], at[t[2]], at[t[3]]) end
    local p, a, b = game:GetService('AssetService'):CreateMeshPartAsync(Content.fromObject(mesh)), part(0), part(1) p.Parent = workspace
    for _, face in mesh:GetFaces() do mesh:RemoveFace(face) end mesh:RemoveUnused()
    local made = p:UnionAsync({a, b}) made.Parent = workspace p:Destroy() a:Destroy() b:Destroy() return made
end
local a, b = solid(), solid() b.Position += Vector3.one
local both = a:UnionAsync({b}) a:Destroy() b:Destroy() return both:IsA('BasePart')""", timeout=30)["values"]
    check(r == [True], "solids made with an emptied mesh, which have no normals, can be joined", r)


def destroyed_copies(h, on):
    # Each small Luau wrapper holds a separate copy of the value in Studio.
    before = private_mb(h, on)
    h("run", on=on, code="""local s = Instance.new('StringValue')
s.Value = string.rep('x', 131072)
for _ = 1, 20 do for _ = 1, 32 do s:Clone():Destroy() end task.wait() end
s:Destroy()""")
    back_at_rest(h, before, f"{on} releases the data of destroyed copies", on)


def first_fonts(h):
    widths = h("run", code="""local ts, p = game:GetService('TextService'), Instance.new('GetTextBoundsParams')
p.Font, p.Text, p.Size, p.Width = Font.fromEnum(Enum.Font.SourceSans), 'Sample ش語🙂', 18, 500
local sync = game:GetService('PluginGuiService'):FindFirstChild('ProbeIcon', true):GetAttribute('StartupWidth')
local first = ts:GetTextBoundsAsync(p).X
local gui = Instance.new('ScreenGui', game:GetService('CoreGui'))
local label = Instance.new('TextLabel', gui) label.Text = 'Testing'
local function matches(font)
    label.Font = font
    return label.TextBounds == ts:GetTextSize(label.Text, label.TextSize, font, label.AbsoluteSize)
end
local legacy, builder = matches(Enum.Font.Legacy), matches(Enum.Font.BuilderSans)
gui:Destroy()
task.wait(.2) return sync, first, ts:GetTextBoundsAsync(p).X, legacy, builder""")["values"]
    check(widths[0] == widths[1] == widths[2], "a plugin's first measurement and GetTextBoundsAsync use fallback fonts", widths)
    check(widths[3:] == [True, True], "first Legacy and BuilderSans label bounds agree with TextService", widths)
    screen = h("run", code="local at = game:GetService('PluginGuiService'):FindFirstChild('ProbeIcon', true):GetAttribute('StartupScreen') return at.X, at.Y")["values"]
    check(screen == [640, 360], "a plugin's first line sees the size of the screen", screen)


def plugin_settings(h):
    flags = h("run", code="""return type(game:GetFastFlag("ActivityHistoryCompactUI")),
type(game:GetFastInt("ActivityFeedEndpointFetchCount")), type(game:GetFastString("TeamCreateLink"))""")["values"]
    check(flags == ["boolean", "number", "string"], "command bar reads plugin settings", flags)


def script_completions(h):
    analysis = EDITOR + """
local seen = false
E:RegisterScriptAnalysisCallback('Seen', 10, function(q) if q.script == s then seen = true end return {diagnostics={}} end)
local start = os.clock()
while not seen and os.clock()-start < 20 do task.wait() end
E:DeregisterScriptAnalysisCallback('Seen')
return seen"""
    check(h("run", code=analysis, timeout=30)["values"] == [True], "analysis finds an unopened script")
    opened = EDITOR + " E:OpenScriptDocumentAsync(s) task.wait(.5) return E:FindScriptDocument(s):GetText() == s.Source and game:GetService('StudioService').ActiveScript == s"
    why = h.refused("complete"); check(why == "Open a script in Edit before asking for completions", "complete says what it needs", why)
    check(h("run", code=opened, timeout=20)["values"] == [True], "a script opens")
    h("run", code=EDITOR + """
local d = E:FindScriptDocument(s)
d:RequestSetSelectionAsync(2, 4, 2, 4)
E:RegisterAutocompleteCallback('Hint', 10, function(q, r)
    if q.textDocument.script == s then
        local range = {start={line=1,character=2}, ["end"]=q.position}
        table.insert(r.items, {label='PluginHint', textEdit={newText='hint', replace=range}})
    end
    return r
end)""")
    items = h("complete", timeout=10)["items"]
    h("run", code=EDITOR + " E:DeregisterAutocompleteCallback('Hint')")
    hint = next((i["textEdit"] for i in items if i["label"] == "PluginHint"), {})
    check(hint.get("newText") == "hint" and hint.get("replace") == [1, 2, 2, 4], "a plugin completes the active script across lines", hint)


def deep_file(h, root):
    """Studio goes into the objects of a file that is text by calls in calls, once to look at them and once to read them."""
    bad = root / "deep.rbxlx"; bad.write_text('<roblox version="4">' + '<Item class="Folder" referent="R">' * 300000 + "</Item>" * 300000 + "</roblox>", "utf8")
    at = time.monotonic(); r = h.refused("open", path=str(bad), timeout=60); bad.unlink()
    check("too many objects inside one another" in r, "a file with 300,000 objects inside one another is refused", round(time.monotonic() - at, 1), r)


def generation(h, studio, image):
    # Exercise the actual job runner without using a generation from the account's quota.
    mesh = dict(studio_id=studio, textPrompt="Chair", maxTriangles=100, size=dict(x=1, y=0, z=2), partNames="back,seat", segmentation="explicit")
    check("size" in h.refused("generate_mesh", **mesh), "a mesh needs positive dimensions")
    check("image URI" in h.refused("generate_mesh", hintImage="unknown", **{"async": True}), "a missing image is refused before generation")
    scene = dict(studio_id=studio, textPrompt="Cabin", images=[image], useMeshGen=False, **{"async": False})
    why = h.refused("generate_scene", boundingBoxSize=dict(x=1, y=2, z=3), boundingBoxPosition=dict(x=0, z=0), **scene)
    check("boundingBoxPosition.y" in why, "invalid scene bounds stop the reference upload", why)
    why = h.refused("generate_procedural_model", studio_id=studio, prompt="Chair", attachedImageUri=image, segmentation="explicit", partNames="seat,,back", **{"async": False})
    check("partNames" in why, "a stored image reaches the procedural generator and an empty part name fails", why)
    why = h.refused("generate_texture", studio_id=studio, instance_path="Workspace", textPrompt="Metal", hintImage=image, keepExistingUv=True, model="Fast", **{"async": False})
    check("MeshPart" in why, "a texture cannot upload the whole workspace", why)
    why = h.refused("segment_mesh", studio_id=studio, instance_path="Workspace", parts=["door"])
    check("two to five" in why, "segmentation needs at least two part names", why)
    h("run", code='local m=Instance.new("Model",workspace) m.Name="ToRig" for i=1,2 do Instance.new("Part",m) end')
    why = h.refused("auto_setup_avatar", studio_id=studio, instance_path="Workspace.ToRig", setup_type="Development",
                    align_front_angle=True, r15_plus=True, reduce_triangles=False, enable_additional_head_processing=True,
                    non_humanoid_rigging=False, decal_to_dynamic_head=False, **{"async": False},
                    classifications=[dict(path="Part", classification="Body")])
    check("uniqueId" in why, "ambiguous avatar classifications require an exact part before upload", why)
    h("run", code="workspace.ToRig:Destroy()")
    avatar = dict(studio_id=studio, avatarName="Pilot", pipelineName="npc", r15Plus=False, dynamicHead=True, **{"async": False})
    check("textPrompt" in h.refused("generate_avatar", textPrompt="", **avatar), "an avatar needs text or an image")
    check("image URI" in h.refused("generate_avatar", attachedImageUri="absent", **avatar), "the avatar reference must be stored")
    why = h.refused("generate_animation", studio_id=studio, generationMode="new", textPrompt="Walk", duration=3, instance_path="Workspace", **{"async": False})
    check("rig Model" in why, "an animation target must be a rig", why)
    check("inputAssetId" in h.refused("generate_animation", inputAssetId="one"), "an R6 animation needs a numeric asset id")
    why = h.refused("generate_animation_from_video", studio_id=studio, datamodel_type="Edit", video_path="relative.mp4", instance_path="Workspace")
    check("absolute" in why, "a video needs an absolute path approved for upload", why)
    job = h("generate_material", studio_id=studio, materialDescription="", materialId="Blue", baseMaterial="Slate", materialPattern="Organic", **{"async": True})
    result = h("wait_job_finished", studio_id=studio, jobId=job["jobId"], timeout=5)
    check(result["status"] == "Failed" and "materialDescription" in result["jobResult"]["error"], "generation reports the reason a job failed", result)
    check("Unknown generation jobId" in h.refused("wait_job_finished", jobId="absent", timeout=0), "a poll knows an absent job")


def before_open(h, place):
    studio = h("list_roblox_studios")["studios"][0]["id"]
    denied = h("tools/call", name="get_permissions", arguments=dict(studio_id=studio, grant=True))
    check(denied["isError"] and "takes no argument" in denied["content"][0]["text"], "MCP cannot grant itself access")
    check("experience_id" in h.refused("get_permissions", studio_id=studio, experience_id=0), "permission targets must be real ids")
    change = dict(studio_id=studio, experience_id=1, reason="Read the experience.",
                  permission="universe:read", allowed=True, changes=[dict(permission="other", allowed="false")], http_domains=[])
    check("boolean" in h.refused("request_permission_change", **change), "a batch needs real booleans")
    denied = h("tools/call", name="request_permission_change", arguments=dict(change, approved=True))
    check(denied["isError"] and "takes no argument" in denied["content"][0]["text"], "approval cannot be a tool argument")
    cloud = dict(studio_id=studio, method="POST", endpoint="//example.com", scopes=["universe:read"], body="{}", bodyEncoding="multipart", files=[])
    check("endpoint" in h.refused("open_cloud_invoke", **cloud), "Open Cloud stays on Roblox")
    cloud.update(method="GET", endpoint="/cloud/v2/universes/1", files=[dict(name="file", path=str(place))])
    check("no body" in h.refused("open_cloud_invoke", **cloud), "a GET cannot attach a file")
    check(h.refused("open_place", studio_id=studio, file_path=str(place), place_id=1, universe_id=1), "a file and a Roblox place cannot both open")
    check("universe_id" in h.refused("list_place", studio_id=studio, source="universe_places", group_id=1)
          and "group_id" in h.refused("list_place", studio_id=studio, source="group", universe_id=1), "group and experience lists need the right id")
    for tool, what in ("open", dict(path=str(place))), ("open_place", dict(studio_id=studio, file_path=str(place))), ("list_place", dict(studio_id=studio, source="recent")):
        check("is not signed in to Studio here" in h.refused(tool, **what, account="nobody here"), f"{tool} works as nobody else when the account it names isn't there")
    return studio


def worked_as(h, studio, opened):
    """Most computers have one account. Where there are more, the open place stays with its own."""
    me, *others = h("accounts")["accounts"]; now = [r["account"] for r in (opened, h("status"))]
    check(me["default"] and not any(a["default"] for a in others), "the account that Studio uses comes first")
    check(now == [{k: me[k] for k in ("id", "name")}] * 2 and h("run", code="return tostring(game:GetService('StudioService'):GetUserId())")["values"] == [str(me["id"])], "a place opens as the default account and says so")
    for name in me["name"].upper(), me["id"], str(me["id"]): check(not h.refused("list_place", studio_id=studio, source="local", account=name), "the open place's own account can be named, by its number too")
    for a in others: check("close it first" in h.refused("list_place", studio_id=studio, source="local", account=a["name"]), "another account needs a place of its own")


def unsaved_place(h, studio):
    check(h.refused("close_place", studio_id=studio, discard_unsaved_changes=False), "closing from MCP cannot discard unsaved changes by default")
    page = h("list_place", studio_id=studio, source="local", query="place", page_size=1, page_index=0)
    check(len(page["results"]) <= 1 and page["has_more"] == (page["total"] > 1), "local place list respects the page size")


def edit(h, root):
    place, other = root / "place.rbxlx", root / "étage.rbxlx"; place.write_text('<roblox version="4"></roblox>', "utf8")
    studio = before_open(h, place)
    check("no place is open" in h.refused("run", code="return 1"), "run without a place is refused")
    for what, why in (b"", "is empty"), (b"no place", "is no Roblox place"), (b"<roblox!\x89\xff\r\n\x1a\n" + bytes(40), "is damaged or not whole"):
        bad = root / "broken.rbxl"; bad.write_bytes(what); r = h.refused("open", path=str(bad), timeout=.01); check(str(bad) in r and why in r, "a file that can't be a place is refused before an engine starts", r)
    bad = root / "broken.rbxlx"; bad.write_text('<roblox version="4"><Item class="Folder">', "utf8"); at = time.monotonic(); r = h.refused("open", path=str(bad), timeout=60); took = time.monotonic() - at
    check(str(bad) in r and "XML" in r and took < 20, "a broken place file is refused with its reason", round(took, 1), r)
    deep_file(h, root)
    # A Studio that Roblox refuses goes for a newer one. rbx keeps the first that has a name here and looked for the plugin of one that was gone.
    n = h.ask("open", path=str(place), timeout=90); early = []; end = time.monotonic() + 100
    while not early or "processes" not in early[-1]:
        if time.monotonic() >= end: raise TimeoutError("no process in status while opening the place")
        time.sleep(.02); early.append(h.answer(h.ask("status")).get("result", {}))
        if n in h.early and "error" in h.early[n]: raise RuntimeError(h.answer(n)["error"])
    r = h.answer(n)["result"]; s = h("status"); check({"preparing": "Roblox Studio is starting.", "headless": s["headless"]} in early and early[-1]["processes"][0]["pid"] == s["processes"][0]["pid"], "status names an engine only once it has signed in", early[0], early[-1], s)
    check(r["place"] == s["place"] == str(place) and s["play"] == "Stopped" and [p["name"] for p in s["processes"]] == ["edit"] and s["processes"][0]["private_mb"] > 50, "open and status", r, s)
    check(r["unsaved"] and s["unsaved"], "Studio adds missing services when it opens an empty file")
    worked_as(h, studio, r); unsaved_place(h, studio)
    h("save"); check(not h("status")["unsaved"], "the first save of an untouched place leaves it clean")
    saved_place(h, studio, place)
    h("capture", path=str(root / "first.png"), width=320, height=180, timeout=30, linger=1); time.sleep(1); s = h("status"); check(not s["unsaved"], "a picture changes nothing in a place without Studio's services", s)
    h.first_line()
    first_service(h, "PluginConnectionService")
    first_fonts(h)
    plugin_settings(h)
    if sys.platform != "darwin":
        values = h("run", code="""local t = {}
for _, name in {"StudioMaxInstanceCount", "StudioPerInstanceMemoryMB", "DeviceRecoveryEnabled2",
    "DeviceRecoveryMaxInWindow", "ReplicatorClearPprTasksOnRemoval", "HttpCurlConnectionCacheSize",
    "PooledControlBlocks", "SQLiteCacheSizePages", "StudioValidateCookieOnCachedLoginTimeoutMs",
    "Http3ConnectionRaceLostLimit", "StudioStartPlayerSleepTimeMs", "EngineApiMetricsActiveThrottle"} do
    table.insert(t, settings():GetFVariable(name))
end
return t""")["values"][0]
        check(values == ["100000", "1", "true", "5", "true", "8", "0", "16", "25000", "0", "0", "0"], "the running engine uses the bundle's settings", values)
    counters(h, root)
    frames = h("run", on="edit", code="""local rs, n = game:GetService('RunService'), 0
local part, ad = Instance.new("Part"), Instance.new("AdGui")
part.Anchored, part.Size, part.CFrame, part.Parent = true, Vector3.new(16, 9, 1), workspace.CurrentCamera.CFrame * CFrame.new(0, 0, -18), workspace
ad.Adornee, ad.Face, ad.Parent = part, Enum.NormalId.Back, part
local c = rs.PreRender:Connect(function() n += 1 end)
for _ = 1, 60 do rs.Heartbeat:Wait() end
c:Disconnect() part:Destroy() return n""")["values"][0]
    check(frames >= 30, "Edit renders in at least half the steps with an AdGui in view and no input", frames)
    r = h("run", code="""local c = game:GetService("CaptureService")
local result = c:StartVideoCaptureAsync(function() end, {})
c:StopVideoCapture()
return result.EnumType == Enum.VideoCaptureStartedResult""", timeout=15)
    check(r["values"] == [True], "a video request gets Studio's answer without a draw", r)
    camera_keys(h)
    recordings(h); forgotten_history(h); edit_that_runs(h); random_unions(h)
    said = "Failed to store camera position"
    r = h("run", code=f"print('{said}') " + "return 0.1 + 0.2, 'ä', nil, {a = {1, 2}}, workspace, '\\255', 1 / 0", on="edit", timeout=20)
    check(r["values"] == [0.1 + 0.2, "ä", None, {"a": [1, 2]}, "Workspace", "\\xFF", "inf"] and any(o["text"] == said for o in r["output"]), "run gives values and output even when a script quotes Studio", r)
    r = h("run", code=r"print('[Roblox][Game] CommandBar:1: sample') print('tag\029\0010\002', {'value'})")
    lines = [o["text"] for o in r["output"]]
    check("[Roblox][Game] CommandBar:1: sample" in lines and 'tag\x1d\x010\x02 {[1] = "value"}' in lines, "script output keeps literal prefixes and control bytes beside tables", lines)
    r = h("run", code="return '\ud83d', '\ud83d\ude42'"); check(r["values"] == ["\ufffd", "\U0001f642"], "a request with half a character in it is answered", r)
    e = h.refused("run", code="local x = nil return x.y"); check("attempt to index nil" in e, "run says what went wrong", e); e = [h.refused("run", code="local t = {} for i = 1, 5000 do t = {t} end return t"), h.refused("play", clients=101), h.refused("capture", width="300")]; check(all("cannot be" in x for x in e), "what cannot be told or taken is refused", e); h("run", code=SCENE); check(h("status")["unsaved"], "a change is unsaved")
    h("run", code="print = function(x) return x end", timeout=5)
    r = h("run", code="local n = print(17) print = nil return n", timeout=5)
    check(r["values"] == [17], "a command can replace print without losing its answer", r)
    r = h("run", code=r"print('\1renium-headless 12345 =A') return string.rep('+', 5000)", timeout=5)
    check(r["values"] == ["+" * 5000] and any(o["text"] == "\1renium-headless 12345 =A" for o in r.get("output", [])), "printed text stays separate from a long command result")
    prints(h, "edit")
    bad = h.refused("run", code=r"local k = setmetatable({}, {__tostring = function() error('\255', 0) end}) return {[k] = 1}", timeout=3)
    check(r"\xFF" in bad, "an error converting a key can itself contain an invalid byte", bad)
    late = h.refused("run", code="task.wait(.2) local t = {} for i = 1, 130 do t = {t} end return t", timeout=.05)
    check("timed out" in late and h("run", code="task.wait(.4) return 7")["values"] == [7], "a late result too deep for JSON cannot fail the next request", late)
    script_calls(h)
    mixed = h("run", code="return {1, nil, 3, tag = 'kept'}")["values"]
    check(mixed == [{"1": 1, "3": 3, "tag": "kept"}], "a hole in a table loses neither numbers nor names", mixed)
    check("same text" in h.refused("run", code="return {[1] = 'number', ['1'] = 'string'}"), "keys that would overwrite one another are refused")
    huge = h.refused("run", code="local t = {1} for i = 1, 42 do t = {t, t} end return t", timeout=4)
    check("over 256 MB" in huge, "an impossible result with shared tables fails before it stalls the editor", huge)
    deep = "local t = 1 for i = 1, %d do t = {t} end return t"
    check(str(h("run", code=deep % 124)["values"]).count("[") == 125 and "124 deep" in h.refused("run", code=deep % 125), "tables lie in one another as deep as a reader of the reply takes")
    script_completions(h)
    bad = h("tools/call", name="save", arguments={"file": str(other)})
    check(bad["isError"] and h.refused("save", path=None) and h("status")["unsaved"] and "LocalScript" not in place.read_text("utf8"), "a malformed Save As leaves the original alone", bad)
    check(h.refused("save", path=str(root) + os.sep) and h("status")["place"] == str(place), "a folder is no name for a save")
    folder = root / "folder.rbxlx"; folder.mkdir()
    check("is a folder" in h.refused("save", path=str(folder)) and h("status")["unsaved"], "Save As identifies a folder with a place extension")
    check(h.refused("save", path=str(other) + "\nsecond.rbxlx", timeout=2) and not other.exists(), "a line break cannot save over a different file")
    h("save"); check("LocalScript" in place.read_text("utf8") and not h("status")["unsaved"], "save writes the place's file while a script is open")
    not_on_roblox(h)
    h("input", on="edit", events=[{"wait": .2}])
    check(not h("status")["unsaved"], "waiting in input leaves a saved place clean")
    closed = EDITOR + " return E:FindScriptDocument(s):CloseAsync(), E:FindScriptDocument(s) == nil"
    check(h("run", code=closed, timeout=20)["values"] == [True, True], "the script closes")
    twins = h("run", code="""local E, P = game:GetService('ScriptEditorService'), plugin or PluginManager():CreatePlugin()
local text = "print('kept')" .. string.rep(' ', 500) local s = Instance.new('Script') s.Source = text s.Parent = workspace P:OpenScript(s)
local c = s:Clone() s.Parent = nil c.Parent = workspace P:OpenScript(c) task.wait(.1) s.Parent = workspace P:OpenScript(s) task.wait(1)
local texts = {}
for _, t in {s, c} do local d = E:FindScriptDocument(t) table.insert(texts, if not d then 'closed' elseif d:GetText() == text then 'kept' else d:GetText()) if d then d:CloseAsync() end t:Destroy() end
return table.concat(texts, ', ')""", timeout=30)["values"]
    check(twins == ["kept, kept"], "an open script that comes back beside its copy keeps its text", twins)
    own = h("run", code="""local P = plugin or PluginManager():CreatePlugin()
local a, b = P:CreatePluginMenu('own a'), P:CreatePluginMenu('own b')
for _ = 1, 20 do a:AddMenu(a) a:Clear() b:AddMenu(a) b:Clear() task.wait() end
a:Destroy() b:Destroy() return true""", timeout=30)["values"]
    check(own == [True], "a menu that was in itself can be cleared and put into another", own)
    h("save", path=str(other), timeout=30); check(other.stat().st_size == place.stat().st_size and h("status")["place"] == str(other), "save with a path writes that file, which is the place's from then on")
    h("run", code="task.delay(.3, function() workspace:AddTag('DuringSave') end)")
    with other.open("rb") as held:
        threading.Timer(.7, held.close).start()  # Delay replacement after Studio has read the place.
        h("save")
    check(h("status")["unsaved"] or base64.b64encode(b"DuringSave") in other.read_bytes(), "a tag added during save is written or still unsaved")
    as_text(h, other)
    outside_edit(h, other)
    late = root / "late.rbxlx"; h.refused("save", path=str(late), timeout=0)
    check(h("save")["place"] == h("status")["place"] == str(late) and b"LocalScript" in late.read_bytes(), "a Save As that finishes after timeout still changes the active file")
    r = h("save", path=str(root / "no ending"), timeout=30); bare = Path(r["place"]); check(bare.is_file() and bare.stem == "no ending", "save says which file it wrote", r)
    bare.chmod(0o444); e = h.refused("save"); check("write-protected" in e, "save says that the file is write-protected", e); bare.chmod(0o666)
    h("run", code="workspace.CurrentCamera:GetPropertyChangedSignal('ViewportSize'):Once(function() workspace:SetAttribute('Resized', true) end)")
    h("save", path=str(other), timeout=30)
    r = h("capture", path=str(root / "edit.png"), width=320, height=180, timeout=30, on="edit"); i = picture(root / "edit.png"); check(r["loaded"] and r["frames"] == 1 and i.size == (320, 180) and share(i, red) > .5, "capture in Edit shows the red wall", r, i.size, share(i, red))
    check(h("status")["unsaved"], "an attribute changed by a callback after save is unsaved")
    edit_level = "settings().Rendering.EditQualityLevel"
    # Studio's view selector can disappear between frames independently of the graphics level.
    selector = 'game:GetService("CoreGui"):FindFirstChild("ViewSelectorScreenGui")'
    old, shown = h("run", code=f"""local g = {selector}
local shown = assert(g, "missing ViewSelectorScreenGui").Enabled
if shown then g.Enabled = false end
local before = {edit_level}.Name {edit_level} = Enum.QualityLevel.Level01 return before, shown""")["values"]
    h("capture", path=str(root / "low.png"), width=320, height=180)
    h("capture", path=str(root / "low.png"), width=320, height=180, frames=2, fps=10)
    stills = {}
    for level in ("Level21", "Level01", "Automatic"):  # The last one goes on from the low level, as on a slow computer.
        h("run", code=f"{edit_level} = Enum.QualityLevel.{level}"); h("capture", path=str(root / "level.png"), width=320, height=180, timeout=30); stills[level] = picture(root / "level.png")
    h("run", code=f"{edit_level} = Enum.QualityLevel.{old}" + (f" {selector}.Enabled = true" if shown else ""))
    check(picture(root / "low.png") == picture(root / "low-00001.png"), "a still uses the chosen Edit quality just as a film does")
    from PIL import ImageChops
    apart = {k: max(most for _, most in ImageChops.difference(stills["Automatic"], stills[k]).getextrema()) for k in ("Level21", "Level01")}  # Two stills of a glowing part are never quite equal.
    check(apart["Level21"] < 8 < apart["Level01"], "a still has the full quality where nobody chose a level", apart)
    r = h("capture"); check(picture(r["path"]).size == (640, 360), "capture without anything has the size of --size", r); Path(r["path"]).unlink()
    phone(h, root)
    took = min(h("run", code="return string.rep('\"', 1500000)")["ms"] for _ in range(3)); check(took < 900, "an answer of 3 MB comes without a pause", took)
    for old, new in (("workspace", "hidden"), ("hidden", "workspace"), ("hidden", "game:GetService('InsertService')")):
        h("run", code=f"""local hidden = Instance.new('Folder', workspace) hidden.Archivable = false
local child = Instance.new('Folder', {old})
workspace.CurrentCamera:GetPropertyChangedSignal('ViewportSize'):Once(function() child.Parent = {new} end)""")
        h("save")
        h("capture", path=str(root / "move.png"), width=240, height=180)
        check(h("status")["unsaved"], f"moving a child from {old} to {new} after save is unsaved")
        # Don't let this capture's return to --size fire the next callback before its save.
        h("wait", on="edit", until="workspace.CurrentCamera.ViewportSize.X == 640")
    edit_after_save(h, root); screen_after_picture(h, root, "edit")
    loaded, hidden = h("run", code="""local gui = Instance.new('ScreenGui', game:GetService('CoreGui'))
gui.Name = 'ImageProbe'
local a, b = Instance.new('ImageLabel', gui), Instance.new('ImageButton', gui)
a.Size, b.Size = UDim2.fromOffset(32, 32), UDim2.fromOffset(32, 32)
b.ImageTransparency = 1
local result, hidden = {}
for i = 1, 2 do
    if i == 2 then b.Visible = false end
    a.Image, b.Image = 'rbxasset://textures/ui/GuiImagePlaceholder.png', 'rbxasset://sounds/action_jump.mp3'
    local untilAt = os.clock() + 3
    repeat task.wait() local _ = b.IsLoaded until a.IsLoaded or os.clock() > untilAt
    task.wait(.3)
    if i == 2 then
        hidden = b.IsLoaded
        b.Visible = true
        repeat task.wait() until not b.IsLoaded or os.clock() > untilAt
    end
    table.insert(result, a.IsLoaded and not b.IsLoaded)
    a, b = b, a
end
return result, hidden""")["values"]
    check(hidden, "a hidden image keeps its last texture until it is shown again")
    check(loaded == [True, True], "IsLoaded follows an image swapped onto a transparent button between captures", loaded)
    clipped = h("run", code="""local gui = Instance.new('ScreenGui', game:GetService('CoreGui'))
local function outside(class, angle, x)
    local box = Instance.new(class, gui)
    box.Size, box.Position = UDim2.fromOffset(48, 48), UDim2.fromOffset(100, 100)
    box.ClipsDescendants, box.Rotation = class ~= "CanvasGroup", angle
    local image = Instance.new("ImageLabel", box)
    image.Position, image.Size = UDim2.fromOffset(x, 8), UDim2.fromOffset(8, 8)
    image.Image = "rbxasset://textures/ui/GuiImagePlaceholder.png"
    return image
end
local r, g, s = outside("Frame", 24, 95), outside("CanvasGroup", 0, 95), outside("ScrollingFrame", 0, 47)
local deadline, result = os.clock() + 3
repeat task.wait() result = {r.IsLoaded, g.IsLoaded, s.IsLoaded} until result[1] or os.clock() > deadline
gui:Destroy()
return result""")["values"][0]
    check(clipped == [True, False, False], "IsLoaded respects rotation, canvas groups and scroll bars", clipped)
    failed = h("run", code="""local cp, image = game:GetService('ContentProvider'), game:GetService('CoreGui').ImageProbe.ImageLabel
local failure, seen = Enum.AssetFetchStatus.Failure
cp:PreloadAsync({image}, function(id, status) seen = id == image.Image and status == failure end)
return seen, cp:GetAssetFetchStatus(image.Image) == failure""")["values"]
    check(failed == [True, True], "an MP3 used as an image fails in the preload callback and the fetch status", failed)
    gone = h("run", code="game:GetService('ContentProvider'):PreloadAsync({'rbxassetid://99999999999999'}) task.wait(.2)").get("output", [])
    check([o["level"] for o in gone if o["text"].startswith("ContentId: rbxassetid://99999999999999 failed due to: ")][:1] == ["warning"], "an image that does not come says why", gone)
    named = h("run", code="""local seen
game:GetService('ContentProvider'):PreloadAsync({'rbxasset://Textures/arrowcursor.PNG'}, function(_, status) seen = status.Name end)
return seen""")["values"]
    check(named == ["Success"], "Studio's own picture comes in whatever case a game writes its name", named)
    textures = h("run", code="""local cp, id = game:GetService("ContentProvider"), "rbxassetid://6663675885"
local label, decal = Instance.new("ImageLabel"), Instance.new("Decal")
label.Image, decal.Texture = id, id
local seen = {}
for _, source in {id, label, id, decal, id} do
    cp:PreloadAsync({source}, function(_, status) table.insert(seen, status.Name) end)
end
return seen""")["values"][0]
    check(textures == ["Failure", "Success", "Failure", "Success", "Success"],
          "a bare image ID can reuse a Decal's texture but not an ImageLabel's", textures)
    job = h.ask("draw", seconds=.5, width=320, height=180, timeout=30, linger=2, on="edit")
    r = h("tools/call", name="status", arguments={})
    check(job not in h.early and not r["isError"] and json.loads(r["content"][0]["text"])["play"] == "Stopped", "MCP status answers during a draw", r)
    check("of" in h.refused("finish", of="drawing"), "a misspelled kind does not end every recording")
    r = h.answer(job)["result"]; check(r["loaded"] and r["frames"] >= 2, "draw for half a second", r)
    state = h("run", code="""local gui = game:GetService('CoreGui').ImageProbe
local icon = gui.ImageButton
local before = icon.IsLoaded
icon.Image = 'rbxasset://sounds/action_jump.mp3'
task.wait(.5)
local after = icon.IsLoaded
icon.Image = 'rbxasset://textures/ui/GuiImagePlaceholder.png'
task.wait(.5)
local restored = icon.IsLoaded gui:Destroy() return before, after, restored""")["values"]
    check(state == [True, False, True], "a drawn image updates between captures without polling IsLoaded", state)
    left_requests(h)


def phone(h, root):
    """While a device is simulated, a picture is its screen: in its shape, and no larger than asked for."""
    sim, sizes, seen = "game:GetService('StudioDeviceSimulatorService')", [], []
    for code in (f"{sim}:SetDeviceAsync('iphone_16') {sim}:SetOrientationAsync(Enum.ScreenOrientation.LandscapeLeft)", f"{sim}:SetOrientationAsync(Enum.ScreenOrientation.Portrait)", f"{sim}:StopSimulationAsync()"):
        h("run", on="edit", code=code); h("wait", seconds=.3); r = h("capture", on="edit", path=str(root / "phone.png"), width=600, height=500, timeout=30, linger=1); size = picture(root / "phone.png").size; check(size == (r["width"], r["height"]), "the answer names a phone's size", size, r); sizes.append(size)
        for _ in range(2): seen.append(h("run", on="edit", code="local v = workspace.CurrentCamera.ViewportSize return v.X, v.Y")["values"]); h("wait", on="edit", until="not game:GetService('Stats'):FindFirstChild('FrameRateManager')", timeout=30)
        if len(sizes) == 1:
            loaded = h("run", code="""local gui = Instance.new("ScreenGui", game:GetService("StarterGui"))
gui.ScreenInsets, gui.ClipToDeviceSafeArea = Enum.ScreenInsets.DeviceSafeInsets, false
local image = Instance.new("ImageLabel", gui)
image.Position, image.Size = UDim2.fromOffset(-18, 30), UDim2.fromOffset(8, 8)
image.Image = "rbxasset://textures/ui/GuiImagePlaceholder.png"
local clipped = gui:Clone()
clipped.ClipToDeviceSafeArea, clipped.Parent = true, gui.Parent
local deadline, result = os.clock() + 3
repeat task.wait() result = {image.IsLoaded, clipped.ImageLabel.IsLoaded} until result[1] or os.clock() > deadline
gui:Destroy() clipped:Destroy()
return result""")["values"][0]
            check(loaded == [True, False], "an image beside a phone's notch loads only when the screen allows it", loaded)
            # At actual resolution Studio drops the scale override. The rotated phone must still set the size.
            scale = h("run", on="edit", code=f"local s = {sim} local old = s:GetScalingModeAsync() s:SetScalingModeAsync(Enum.DeviceSimulatorScalingMode.ActualResolution) return old.Name")["values"][0]
        elif len(sizes) == 2:
            if sys.platform == "darwin":
                h("run", code=f"local s = {sim} s:SetDeviceAsync('hd_1080') s:SetResolutionAsync(3840, 2160)")
                h("wait", until="workspace.CurrentCamera.ViewportSize == Vector2.new(3840, 2160)", timeout=5)
                check(True, "the camera gets the simulated 4K screen")
                h("run", code=f"{sim}:SetResolutionAsync(4097, 4096)")
                error = h.refused("capture", width=480, height=270)
                check("smaller device resolution" in error, "Metal refuses an oversized screen even for a small picture", error)
            h("run", on="edit", code=f"{sim}:SetScalingModeAsync(Enum.DeviceSimulatorScalingMode.{scale})")
    lying, standing, none = sizes
    check(lying[0] == 600 > 2 * lying[1] and standing[1] == 500 > 2 * standing[0] and none == (600, 500), "a picture is the simulated phone's screen", sizes)
    check(seen[0] == seen[1] and seen[2] == seen[3] and seen[0][0] > seen[0][1] and seen[2][1] > seen[2][0], "scripts see the phone's screen without a renderer as well", seen)


def panel_input(h, panel):
    r = h("look", panel=panel, on="edit", timeout=20)["shows"]; check([(v["class"], v.get("placeholder") or v["text"], v["at"], v["size"]) for v in r] == [("TextBox", "a word", [50, 50], [80, 20]), ("TextButton", "Take", [150, 50], [80, 8]), ("TextButton", "Load", [150, 90], [80, 20])], "look tells what the panel shows and where, excluding scrollbars", r)
    sid = h("list_roblox_studios")["studios"][0]["id"]
    guis = h("list_plugin_guis", studio_id=sid)["guis"]
    pid, = [g["plugin_gui_id"] for g in guis if g["title"] == panel]
    png = Path(h("capture_plugin_gui", studio_id=sid, plugin_gui_id=pid)["path"])
    check(picture(png).getcolors(1) is None, "the plugin id captures a nonblank panel")
    png.unlink()
    actions = h("list_plugin_actions", studio_id=sid)["actions"]
    if actions:
        row = actions[0]
        result = h("open_plugin", studio_id=sid, data_model=row["dataModel"], plugin_type=row["pluginType"],
                   plugin_id=row["pluginId"], item_id=row["itemId"], open=row["open"])
        check(result["action"]["open"] == row["open"], "repeating a toggle state keeps it")
    target = dict(plugin_gui_id=pid, datamodel_type="Edit", studio_id=sid)
    h("user_mouse_input", **target, actions=[dict(action="mouseButtonClick", mouse_button="left", x=50, y=50)])
    h("user_keyboard_input", **target, actions=[dict(action="textInput", text_inputs="typed")])
    h("input", panel=panel, events=[{"mouse": "left", "at": "Take"}])


def open_panel(h, panel):
    check("timed out" in h.refused("press", id="Panel", timeout=0), "an expired press leaves the panel closed")
    e = [h.refused("press", id=k) for k in ("Never", "Nothing")] + [h.refused("look", panel=panel), h.refused("press", id="Nothing", timeout=1)]; check(all(map(str.__contains__, e, ("disabled", "no plugin shows", "no open panel", "no plugin shows"))), "what cannot be pressed or seen is refused", e)
    a, b, r = (h("press", id=k, timeout=30)["panels"] for k in (panel, "Panel", "Panel")); check([len(a), len(b), [p["title"] for p in r]] == [1, 0, [panel]], "a panel is opened by its name, closed and opened by its plugin's button", a, b, r)
    shots = h.port.resolve().parent; film = beside(h, "capture", panel=panel, path=str(shots / "closes.png"), frames=900, fps=30); end = time.monotonic() + 10
    while not (shots / "closes-00000.png").exists() and time.monotonic() < end: time.sleep(.05)
    at = time.monotonic(); h("press", id=panel); r = film(); took = time.monotonic() - at; check(took < 8 and r["frames"] < 900, "a film of a panel ends when the panel closes", took, r)
    h("run", on="edit", code="workspace:SetAttribute('PanelLater', os.clock())"); r = h("look", panel=panel)["shows"]; check(len(r) == 3, "a panel that a plugin opens a second later is waited for", r)
    panel_input(h, panel)


def presses(h, on, at, title="", count="n"):
    """Twenty clicks of a script in one frame. Studio drops all but the first unless it is told not to."""
    return h("run", on=on, code=f"""local U, B, n = game:GetService('UserInputService'), Enum.UserInputType.MouseButton1, 0
local window for _, g in game:GetService('PluginGuiService'):GetChildren() do if g:IsA('PluginGui') and g.Title == '{title}' then window = g end end
local hand, at = if window then U:CreateVirtualInput(window) else U:CreateVirtualInput(), Vector2.new({at[0]}, {at[1]})
local hears = U.InputBegan:Connect(function(i) if i.UserInputType == B then n += 1 end end)
hand:SendMousePosition(at) task.wait()
local had = {count}
for _ = 1, 20 do hand:SendMouseButton(at, B, true, 1) hand:SendMouseButton(at, B, false, 1) end
local till = os.clock() + 3 repeat task.wait() until {count} - had >= 20 or os.clock() > till
hears:Disconnect() return {count} - had""")["values"][0]


def fingers(h, panel):
    clicks = "workspace:GetAttribute('Clicks')"; take = next(v["at"] for v in h("look", panel=panel)["shows"] if v["text"] == "Take")
    n = presses(h, "edit", take, panel, clicks); check(n == 20, "a plugin's panel hears every click a script makes in one frame", n)
    had = h("run", on="edit", code=f"return {clicks}")["values"][0]
    h("input", panel=panel, events=[{"touch": 1, "at": "Take"}, {"touch": 2, "state": "down", "at": "Take"}, {"touch": 2, "state": "up", "at": "Take"}])
    n = h("run", on="edit", code=f"return {clicks}")["values"][0] - had; check(n == 2, "a finger over a panel is the left mouse button", n)
    e = h.refused("input", panel=panel, events=[{"touch": 1, "state": "down", "at": [5, 5]}, {"touch": 2, "state": "down", "at": [9, 5]}]); h("input", panel=panel, events=[{"mouse": "left", "state": "up", "at": [5, 5]}]); check("one finger at a time" in e, "a panel refuses a second finger", e)


def panel_image(h, on):
    loaded = h("run", on=on, code="""local icon = game:GetService('PluginGuiService'):FindFirstChild('ProbeIcon', true)
local untilAt = os.clock() + 3
repeat task.wait() until icon.IsLoaded or os.clock() > untilAt
return icon.IsLoaded""")["values"][0]
    check(loaded, f"the image in a plugin panel loads before its first picture on {on}")


def plugin_asks(h, file):
    status = h("managePlugin", action="status", asset=1, timeout=10)
    check(status["installed"] is False, "an absent store plugin is not installed", status)
    def noted(name): return h("run", on="edit", code=f"return workspace:GetAttribute('{name}')")["values"][0]
    r = h("press", id="Pick"); h("press", id="507766388"); check(r["question"]["answers"][0]["text"] == "Cancel" and noted("Picked") == 507766388, "what Studio asks for a plugin is told and answered", r, noted("Picked"))
    # Never Save: that puts it on Roblox.
    r = h("press", id="Keep"); g = h("press", id="Cancel", saveAs={"name": "Oak"}); h("run", code="game:GetService('Selection'):Set({})")
    check('save "Wall"' in r["question"]["text"] and [a["text"] for a in r["question"]["answers"]] == ["Save", "Cancel"] and "question" not in g, "what a plugin saves to Roblox waits for an answer", r, g)
    # It counts two seconds. On a computer with many tests at once one count can be low, so the best of three says it.
    for n in range(3):
        h("press", id="Steps"); time.sleep(5.5); n = noted("Steps")
        if n > 60: break
    check(n > 60, "a plugin's listeners get their steps while nothing happens", n)
    q = h("press", id="Access").get("question", {})
    if "Read the sample" in q.get("text", ""):
        h("press", id="Allow", files=[str(file)])
    h("wait", on="edit", until="workspace:GetAttribute('Granted') ~= nil", timeout=5)
    check(noted("Granted") == 1, "the plugin receives the file after its permission prompt", q)


def file_dialogs(h, root, file):
    wall = root / "wall.rbxmx"
    h("press", id="Save", files=[str(wall)])
    saved = h("run", code="return workspace:GetAttribute('Saved')")["values"]
    check(saved == [True] and "Wall" in wall.read_text(), "a plugin saves the selection to a file")
    h("run", code="PICKED = game:GetService('StudioService'):PromptImportFileAsync({ 'txt' })", files=[str(file)])
    r = h("run", code="return PICKED:GetBinaryContents()")["values"]
    check(r == ["from a file"], "a file can still be read after the request that picked it", r)


def menus_left(h, noted):
    m = h("press", id="Brief")["menu"]; h("run", code="workspace:SetAttribute('Brief', 'close')"); h("wait", on="edit", until="workspace:GetAttribute('Brief') ~= 'close'", timeout=10); h("press", id="Menu"); h("press", id="Second"); check([i["text"] for i in m] == ["Short"] and (noted("Brief"), noted("Chosen")) == (True, "Second"), "a menu that its plugin destroys while it is shown is closed, and the next one works", m, noted("Brief"), noted("Chosen"))
    m = h("press", id="Ring")["menu"]; h("press", id="Round"); inner = m[0].get("items") or [{}]; check([i["text"] for i in m + inner] == ["B", "Round", "A"] and inner[1]["items"] == [] and noted("Ring") == "Round", "a menu that is also in its own submenu is told once", m, noted("Ring"))
    names = lambda r: [i["text"] for i in r.get("menu") or []]; seen = [names(h("press", id=i)) for i in ("Two", "Upper", "Lower")]; v = noted("Upper"), noted("Lower"); h("press", id="Two"); h("press", id="Menu"); left = noted("Upper"), noted("Lower"); h("press", id="Second")
    check(seen == [["Upper"], ["Lower"], []] and v == ("Upper", "Lower") and left == ("nothing", "nothing"), "of two menus the one below is there again when the upper one closes, and pressing something else closes both", seen, v, left)
    h("run", code="workspace:SetAttribute('Same', nil) workspace:SetAttribute('Lower', nil) workspace:SetAttribute('Upper', nil)"); took = []
    for name in "Same", "Two":
        h("press", id=name); at = time.monotonic(); h("input", on="edit", events=[{"mouse": "left", "at": [320, 180]}], timeout=20); took.append(round(time.monotonic() - at, 1)); time.sleep(.2)
    left = [noted(k) for k in ("Same", "Upper", "Lower")]
    check(left == [2, "nothing", "nothing"] and max(took) < 5, "a click elsewhere closes a menu that was opened twice and two that are open over each other", left, took)
    h("press", id="Odd"); h("wait", on="edit", until="workspace:GetAttribute('Odd')", timeout=10); check(noted("Odd") is True, "a panel opens with a text in place of what it should be told, which Studio lets a plugin give")


def plugins(h, root):
    """What a plugin does for a person at the window it does for whoever asks here."""
    panel, noted = "Probe panel", lambda k: h("run", code=f"return workspace:GetAttribute('{k}')", on="edit")["values"][0]; file = root / "word.txt"; file.write_text("from a file"); r = h("plugins", timeout=30); buttons = {b["text"]: b for b in r["buttons"]}
    check({"user_Own.lua", "user_Given.lua", "user_Given-2.lua"} <= {p["id"] for p in r["plugins"]} and {"Given", "Panel", "Menu"} <= set(buttons) and not buttons["Never"]["enabled"] and sorted((p["title"], p["open"]) for p in r["panels"]) == [("Given", False), (panel, False)], "the user's plugins and the one it was given are there, with their buttons and a panel nobody has opened", r)
    open_panel(h, panel)
    panel_image(h, "edit")
    h("input", panel=panel, events=[{"mouse": "left", "at": [150, 90]}], files=[str(file)]); r = noted("Word"), noted("Loaded"); check(r == ("typed", "from a file"), "the panel takes clicks and text, and its plugin the file", r)
    # open_panel pressed Take once. Send the other nine in a single request.
    h("input", panel=panel, events=[{"mouse": "left", "at": "Take"}] * 9)
    clicks = noted("Clicks"); check(clicks == 10, "each click in a panel reaches the plugin before input returns", clicks)
    fingers(h, panel)
    e = [h.refused("input", panel=panel, events=[v]) for v in ({"mouse": "left", "at": "Nowhere"}, {"text": "lost"})]; check('"Nowhere" is not shown' in e[0] and "no TextBox has the focus" in e[1], "a click on what is not there is refused, and text that nothing takes", e)
    # Keep the Edit renderer into Solo so the client binds to it before the first picture.
    r = h("capture", path=str(root / "panel.png"), panel=panel, width=200, height=120, linger=30); i = picture(root / "panel.png"); check(i.size == (200, 120) and share(i, green) > .6, "a picture of the panel", r, i.size, share(i, green))
    x, y = next(v["at"] for v in h("look", panel=panel)["shows"] if v["text"] == "Load"); r = [green(i.getpixel((x + n, y))) for n in (-43, -38, 38, 43)]; check(r == [True, False, False, True], "a button stands in the panel's picture where look tells it, in its size", x, y, r)
    r = h("press", id="Menu"); h("press", id="Second"); v = noted("Chosen"); h("press", id="Menu"); g = h("press", id="Given"); check([m["text"] for m in r["menu"]] == ["Second"] and (v, noted("Chosen")) == ("Second", "nothing"), "a plugin's menu is shown and chosen from, and closes when something else is pressed", r, v, noted("Chosen"))
    menus_left(h, noted)
    h("input", panel=panel, events=[{"mouse": "left", "at": "Word"}, {"text": "finished"}])
    check(noted("Opened"), "opening a panel gives it focus before its first click")
    h("input", panel="Given", events=[{"mouse": "left", "at": [40, 60]}])
    check(noted("Committed") == "finished", "clicking another panel releases the text box")
    r = h("press", id="Drag", files=[str(file)])
    check(any(o["level"] == "warning" and "unused" in o["text"] for o in r.get("output", [])), "press reports files no dialog took", r)
    h("input", panel=panel, events=[{"mouse": "left", "state": "down", "at": "Take"}, {"wait": .2}])
    h("input", panel="Given", events=[{"mouse": "left", "state": "up", "at": [40, 60]}, {"wait": .2}])
    check(noted("Drop") == "parcel", "a drag carries the plugin's data to another panel")
    r = h("look", panel="Given"), h("press", id="Given"); check(len(g["panels"]) == 2 and r[0]["shows"] == [] and len(r[1]["panels"]) == 1, "a button and a panel with the same name", g, r)
    file_dialogs(h, root, file)
    mesh = root / "größe.obj"
    mesh.write_text("o shape\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n")
    rig = h("run", code="local ok, rig = pcall(function() return PluginManager():CreatePlugin():ImportFbxRigAsync(false) end) if not ok then return rig end local class = rig.ClassName rig:Destroy() return class", files=[str(mesh)])["values"]
    # It uploads the mesh, which Roblox refuses for a while after several of these in a minute.
    check(rig == ["Model"] or "StatusCode: 429" in str(rig), "the 3D import dialog takes the supplied file without opening a native window", rig)
    plugin_asks(h, file)
    edit_tool(h)
    r, e = h("press", id=panel), h.refused("look", panel=panel); check(r["panels"] == [] and "no open panel" in e, "a panel is closed by its name", r, e)


def edit_tool(h):
    click = [{"mouse": "left", "at": [320, 100]}, {"wait": .2}]
    h("press", id="Tool"); h("input", on="edit", events=click)
    hit = h("run", code="return workspace:GetAttribute('Hit'), workspace:GetAttribute('Tool')")["values"]
    check(hit == ["Wall", "None"], "the plugin owns the mouse while its tool is active", hit)
    h("run", code="game:GetService('Selection'):Set({})"); h("input", on="edit", events=click)
    check(h("run", code="return game:GetService('Selection'):Get()[1] == workspace.Wall")["values"] == [True], "Studio selects parts again after the plugin releases the mouse")
    h("run", code="local p = Instance.new('Part', workspace) p.Name = 'Probe' p.Anchored = true")
    # With the part centred 20 studs ahead at 640x360, drag the X handles and the Z ring.
    for tool, start, end, changed in (
        ("Move", [377, 180], [477, 180], "p.Position.X > 5"),
        ("Scale", [367, 180], [467, 180], "p.Size.X > 10"),
        ("Rotate", [360, 220], [360, 140], "math.abs(p.Orientation.Z) > 45"),
    ):
        h("run", code="local p = workspace.Probe p.Size = Vector3.new(6, 6, 2) p.CFrame = CFrame.new(0, 0, -20) game:GetService('Selection'):Set({p})")
        h("press", id="Use " + tool)
        h("input", on="edit", events=[{"wait": .25}, {"state": "move", "at": start}, {"wait": .1}, {"mouse": "left", "state": "down", "at": start},
                                      {"wait": .1}, {"state": "move", "at": end}, {"mouse": "left", "state": "up", "at": end}, {"wait": .1}])
        check(h("run", code="local p = workspace.Probe return " + changed)["values"] == [True], tool + " changes the part under its handle")
    h("press", id="Use Select")
    h("run", code="workspace.Probe:Destroy()")


def prints(h, on):
    """An answer holds what its own code printed, and of very much the beginning and the end."""
    late = []
    for n in range(16):
        r = h("run", on=on, code=f"print('own {n}') {'task.wait() ' * (n % 2)}warn('last {n}')")
        lines = [o["text"] for o in r.get("output", []) if o["text"].startswith(("own ", "last "))]
        if lines != [f"own {n}", f"last {n}"]: late.append((n, lines))
    check(not late, f"what a command prints on {on} comes with its own answer", late)
    said = h("run", on=on, code="local m = Instance.new('ModuleScript') m.Name = 'Odd' print(m, {m, 'x', {2}}, {}) print({far = {m}}, '{') print({'a'}) warn({a = 'b'}) task.spawn(error, {m})")["output"]
    said = [(o["level"], o["from"], o["text"]) for o in said if not o["text"].startswith("Stack ")]; want = [("print", 'Odd {[1] = Odd, [2] = "x", [3] = {[1] = 2}} {}'), ("print", '{["far"] = {[1] = Odd}} {'), ("print", '{[1] = "a"}'), ("warning", '{["a"] = "b"}'), ("error", "{[1] = Odd}")]
    check(said == [(level, on, text) for level, text in want], f"an object printed on {on} is its name, also in a table", said)
    lines = [o["text"] for o in h("run", on=on, code="for n = 1, 700 do print('row', n) end")["output"]]
    rows = [int(l[4:]) for l in lines if l.startswith("row ")]; gap = next((i for i, n in enumerate(rows, 1) if i != n), 0)
    check(gap > 200 and rows[gap - 1:] == list(range(rows[gap - 1], 701)) and len(rows) - gap > 200 and any("lines are left out here" in l for l in lines), f"of very long output on {on} the first and the last lines stay", len(lines), gap, rows[-1:])
    heard = h("run", on=on, code="for _, m in game:GetService('LogService'):GetLogHistory() do if m.message:find('GetLogHistory', 1, true) or m.message:find('Renium', 1, true) then return m.message end end return true")["values"]
    check(heard == [True], f"the log on {on} holds no command's own text", heard)


def tested(h, root, on):
    """The same plugin beside a test."""
    r = h("press", id="Probe panel"); s = h("look", panel="Probe panel")["shows"]; h("input", panel="Probe panel", events=[{"mouse": "left", "at": "a word"}, {"text": on}, {"mouse": "left", "at": "Take"}]); v = h("run", on=on, code="return workspace:GetAttribute('Word')")["values"]
    h("capture", path=str(root / f"panel-{on}.png"), panel="Probe panel"); check(len(r["panels"]) == 1 and len(s) == 3 and v == [on] and share(picture(root / f"panel-{on}.png"), green) > .6, f"a plugin's panel works in a test, on the {on}", r, s, v)


def inputs(h):
    pad = [{"key": "ButtonA"}, {"key": "Thumbstick1", "at": [0, 1]}, {"wait": .2}, {"key": "Thumbstick1"}]
    seen = "local p = game:GetService('Players').LocalPlayer return p:GetAttribute('Seen') or '', p:GetAttribute('Wheel'), p:GetAttribute('Mouse'), p.PlayerGui.ScreenGui.Box.Text"; h("wait", until="game:GetService('Players').LocalPlayer:FindFirstChild('PlayerGui') and game:GetService('Players').LocalPlayer.PlayerGui:FindFirstChild('ScreenGui')", on="client")
    expired = h.refused("input", events=[{"key": "H"}], timeout=0)
    bad = h.refused("input", events=[{"key": "Q", "state": "down"}, {"state": "move", "by": [False, 1]}, {"key": "Q", "state": "up"}])
    missing = h.refused("input", events=[{"key": "Q"}, {"state": "move", "at": [5, 7, None]}])
    r = [v for v in h("look")["shows"] if v["name"] in ("Box", "Flat")]; check([v["at"] for v in r] == [[550, 315], [550, 340]] and r[1]["text"] == "no height \ufffd", "look tells what the player's screen shows, also the text of a label without a height, whose last letter is cut in two", r); h("input", events=[{"mouse": "left", "at": "Box"}, {"text": "hello"}, {"key": "Return"}], on="client", timeout=20)
    h("input", events=[{"key": "W", "state": "down"}, {"wait": .2}, {"key": "W", "state": "up"}, {"mouse": "left", "at": [300, 100]}, {"mouse": "right", "at": [300, 100]}, {"mouse": "left", "state": "move", "at": [200, 120]}, {"state": "move", "by": [20, 0]}, {"wheel": -2}, *pad, {"touch": 1, "state": "down", "at": [300, 100]}])
    h("input", events=[{"touch": 1, "state": "move", "at": [320, 110]}, {"touch": 1, "state": "up", "at": [320, 110]}])
    names, wheel, mouse, text = h("run", code=seen)["values"]; want = {"KeyboardW", "-KeyboardW", "MouseButton1None", "-MouseButton1None", "MouseButton2None", "MouseMovementNone", "MouseWheelNone", "TouchNone", "-TouchNone"}
    check("event 2" in bad and "event 2" in missing and "KeyboardQ" not in names, "an invalid move refuses the whole sequence before pressing a key", bad, missing, names)
    check("timed out before" in expired and "KeyboardH" not in names.split(), "an expired input never presses a key", expired, names)
    h("run", on="server", code="return true")
    lost = h.refused("input", events=[{"key": "K", "state": "down"}, {"key": "K"}])
    down = h("run", code="return game:GetService('UserInputService'):IsKeyDown(Enum.KeyCode.K)")["values"]
    h("input", events=[{"key": "K", "state": "up"}])
    check("already down" in lost and down == [True], "a tap cannot release a key held on the client after a server command", lost, down)
    want.update(("Gamepad1ButtonA", "Gamepad1Thumbstick1"))
    check(want <= set(names.split()), "the game sees keys, buttons, wheel and touch events, missing", want - set(names.split()), names); check(text == "hello" and wheel == -2 and mouse == "220", "the text, the wheel's notches and the pointer's place are right", text, wheel, mouse)
    h("run", on="client", code="local gui = Instance.new('ScreenGui', game.Players.LocalPlayer.PlayerGui) gui.Name, gui.DisplayOrder, gui.IgnoreGuiInset = 'Cover', 9, true local lid = Instance.new('Frame', gui) lid.Name, lid.Active, lid.Size = 'Lid', true, UDim2.fromScale(1, 1) task.wait(.1)")
    covered = h.refused("input", on="client", events=[{"mouse": "left", "at": "Box"}, {"text": "lost"}]); h("run", on="client", code="game.Players.LocalPlayer.PlayerGui.Cover:Destroy()")
    check("no TextBox has the focus" in covered and "PlayerGui.Cover.Lid lies on top" in covered, "text after a click on a covered box is refused with what covers it", covered)
    for kind in ("DragDetector", "UIDragDetector"):
        for asks in ("d:AddConstraintFunction(1, ends)", f"d.DragStyle = Enum.{kind}DragStyle.Scriptable d:SetDragStyleFunction(ends)"):
            at = h("run", on="client", code=f"""local cam, player, d = workspace.CurrentCamera, game.Players.LocalPlayer, Instance.new('{kind}') local size = cam.ViewportSize local held
if d:IsA('DragDetector') then
    cam.CameraType, cam.CFrame = Enum.CameraType.Scriptable, CFrame.new(0, 500, 0) held = Instance.new('Part') held.Anchored, held.Size, held.Position, held.Parent = true, Vector3.one * 4, Vector3.new(0, 500, -9), workspace
    d.RunLocally, d.MaxActivationDistance = true, 1000
else
    held = Instance.new('ScreenGui') held.DisplayOrder, held.Parent = 9, player.PlayerGui
    local box = Instance.new('Frame', held) box.AnchorPoint, box.Position, box.Size = Vector2.one / 2, UDim2.fromScale(.5, .5), UDim2.fromOffset(60, 60)
end
_G.drags, _G.held = 0, held local function ends(moved) _G.drags += 1 d:Destroy() return moved end
{asks} d.Parent = held:FindFirstChild('Frame') or held task.wait(.1) return size.X // 2, size.Y // 2""")["values"]
            h("input", on="client", events=[{"state": "move", "at": at}, {"wait": .1}, {"mouse": "left", "state": "down", "at": at}, *({"state": "move", "at": [at[0] + n, at[1]]} for n in (4, 8, 12)), {"mouse": "left", "state": "up", "at": [at[0] + 12, at[1]]}])
            r = h("run", on="client", code="_G.held:Destroy() workspace.CurrentCamera.CameraType = Enum.CameraType.Custom return _G.drags")["values"]; check(r == [1], f"a drag ends when its own function destroys the {kind}", asks, r)
    # After the swipe, Studio's chat scroller can take the next mouse press below its layer.
    h("run", on="client", code="""local gui = game.Players.LocalPlayer.PlayerGui.ScreenGui
gui.DisplayOrder = 7
local b = Instance.new("TextButton")
b.Name, b.Text, b.Size = "Tilted", "", UDim2.fromOffset(118, 22)
b.Position, b.Rotation = UDim2.fromOffset(-71, 218), 58
b.Activated:Once(function() b:Destroy() end)
b.Parent = gui""")
    h("input", on="client", events=[{"mouse": "left", "at": "Tilted"}])
    check(h("run", on="client", code="return game.Players.LocalPlayer.PlayerGui.ScreenGui:FindFirstChild('Tilted') == nil")["values"] == [True], "a named click hits the visible part of a rotated button")
    found = h("run", on="client", code="""local screens, steps = game.Players.LocalPlayer.PlayerGui, game:GetService("RunService").Heartbeat
local box, found = Instance.new("Frame"), {}
box.Size, box.Parent = UDim2.fromOffset(20, 20), screens.ScreenGui
for x = 0, 300, 100 do
	box.Position = UDim2.fromOffset(x, 200)
	steps:Wait() steps:Wait()
	local at = box.AbsolutePosition
	table.insert(found, table.find(screens:GetGuiObjectsAtPosition(at.X + 9, at.Y + 9), box) ~= nil)
end
box:Destroy()
return found""")["values"][0]
    check(found == [True] * 4, "a script finds an interface object at its place wherever it moves, although nothing is drawn", found)
    pull = "local pulled = game:GetService('UserInputService'):GetGamepadState(Enum.UserInputType.Gamepad1) for _, i in pulled do if i.KeyCode.Name == 'ButtonR2' then return math.round(i.Position.Z * 100) end end"
    pulls = []
    for at in (.7, 0):
        h("input", events=[{"key": "ButtonR2", "at": [at]}, {"wait": .1}]); pulls += h("run", code=pull)["values"]
    bad = h.refused("input", events=[{"key": "ButtonR2", "at": [1.5]}])
    check(pulls == [70, 0] and "0 to 1" in bad, "a trigger stays pulled as far as asked", pulls, bad)
    n = presses(h, "client", [300, 100]); check(n == 20, "a game hears every click a script makes in one frame", n)
    # Studio looks at a finger once a frame. These frames take longer than a tap may.
    # The chat log can cover the first tap at DisplayOrder 6.
    h("run", on="client", code="""local gui = Instance.new("ScreenGui") gui.Name = "Slow" gui.DisplayOrder = 7 local b = Instance.new("TextButton") b.Size = UDim2.fromScale(1, 1) b.Parent = gui gui.Parent = game.Players.LocalPlayer.PlayerGui
local heard = {} local function hear(what) table.insert(heard, what) gui:SetAttribute("Heard", table.concat(heard, " ")) end
b.TouchTap:Connect(function() hear("tap") end) b.TouchLongPress:Connect(function(_, state) hear("long" .. state.Name) end) b.TouchSwipe:Connect(function(way) hear(way.Name) end)
game:GetService("RunService").PreRender:Connect(function() local t = os.clock() while gui.Parent and os.clock() - t < .25 do end end)""")
    finger = lambda state, x: {"touch": 1, "state": state, "at": [x, 150]}
    h("input", timeout=40, events=[finger("down", 200), {"wait": .05}, finger("up", 200), finger("down", 200), {"wait": .6}, finger("up", 200), finger("down", 200), *[finger("move", x) for x in (240, 280, 320)], finger("up", 320)])
    heard = h("run", on="client", code="local gui = game.Players.LocalPlayer.PlayerGui.Slow gui:Destroy() return gui:GetAttribute('Heard')")["values"]
    check(heard == ["tap longBegin longEnd Right"], "a tap, a long press and a swipe stay what they are at four frames a second", heard)
    h("input", events=[{"state": "move", "at": [240, 150]}])
    check(h("run", code="return game:GetService('UserInputService'):GetLastInputType().Name")["values"] == ["MouseMovement"], "a move after touch switches back to the mouse")


def controllers(h):
    """What Studio's Controller Emulator connects."""
    now = "local U = game:GetService('UserInputService') return U:GetStringForKeyCode(Enum.KeyCode.ButtonA), #U:GetConnectedGamepads()"; seen = []
    for name in ("PS5", "XboxOne", "none"): h("input", events=[{"controller": name}, {"wait": .2}]); seen.append(h("run", code=now)["values"])
    check(seen == [["ButtonCross", 1], ["ButtonA", 1], ["ButtonA", 0]], "a game knows a simulated controller by its kind, and that it has gone", seen)
    bad = [h.refused("input", events=e) for e in ([{"controller": "TVRemote"}, {"key": "ButtonA"}], [{"part": "LeftHand", "at": [0, 0, -1]}], [{"controller": "PS6"}])]
    check("TVRemote has no ButtonA" in bad[0] and "nobody wears a headset" in bad[1] and "Generic, PS4" in bad[2], "a key it lacks, a hand without a headset and an unknown controller are refused", bad)
    # Studio's emulator takes the keyboard, and W is its left stick.
    now = "local U = game:GetService('UserInputService') local stick for _, i in U:GetGamepadState(Enum.UserInputType.Gamepad1) do if i.KeyCode == Enum.KeyCode.Thumbstick1 then stick = i.Position.Y end end return stick or 0, U:IsKeyDown(Enum.KeyCode.W)"; seen = []
    key = lambda state: {"key": "W", "state": state}
    for events in ([key("down")], [{"controller": "PS5"}], [key("down")], [key("up")], [{"controller": "none"}, key("down")], [key("up")]): h("input", events=[*events, {"wait": .1}]); seen.append(h("run", code=now)["values"])
    check(seen == [[0, True], [0, False], [1, False], [0, False], [0, True], [0, False]], "a simulated controller takes the keyboard and gives it back", seen)
    bad = h.refused("input", events=[{"controller": "PS5"}, {"key": "F6"}]); h("input", events=[{"controller": "none"}])
    check("PS5 has no use for F6" in bad, "a key that a simulated controller has no use for is refused", bad)


def phone_input(h):
    """Scripts count from beside a phone's notch, fingers and pictures from the corner of its whole screen."""
    devices = "game:GetService('StudioDeviceSimulatorService')"
    h("run", on="client", code=devices + """:SetDeviceAsync("iphone_16")
local gui = Instance.new("ScreenGui") gui.Name, gui.DisplayOrder, gui.ScreenInsets = "Phone", 9, Enum.ScreenInsets.None
local button = Instance.new("TextButton") button.Text, button.Size, button.Position = "Far corner", UDim2.fromOffset(60, 20), UDim2.new(1, -60, 1, -20)
local heard, from = {}, nil
local function hear(what) table.insert(heard, what) gui:SetAttribute("Heard", table.concat(heard, " ")) end
button.Activated:Connect(function(input) hear(input.UserInputType.Name) end)
local U = game:GetService("UserInputService")
U.TouchStarted:Connect(function(input) from = input.Position end)
U.TouchEnded:Connect(function(input) if input.Position ~= from then hear(math.round(input.Position.X - from.X)) end end)
button.Parent, gui.Parent = gui, game.Players.LocalPlayer.PlayerGui""", timeout=20)
    try:
        h("input", events=[{"touch": 1, "at": "Far corner"}, {"mouse": "left", "at": "Far corner"}, {"mouse": "left", "state": "down", "at": [420, 150]}, {"state": "move", "at": [450, 150]}, {"state": "move", "by": [10, 0]}, {"mouse": "left", "state": "up"}], timeout=20)
        heard = h("run", on="client", code="local gui = game.Players.LocalPlayer.PlayerGui.Phone gui:Destroy() return gui:GetAttribute('Heard')")["values"]
        check(heard == ["Touch Touch 40"], "a finger and the mouse reach a button beside a phone's notch, and the mouse drags like a finger", heard)
    finally: h("run", on="client", code=devices + ":StopSimulationAsync()", timeout=20)


def style_rules(h):
    """Ordinary Studio closes over a rule for a class and a tag within one for a pseudo element."""
    r = h("run", on="client", code="""local gui, frame, sheet, link = Instance.new("ScreenGui"), Instance.new("Frame"), Instance.new("StyleSheet"), Instance.new("StyleLink")
local function rule(selector, name, value, parent) local r = Instance.new("StyleRule") r.Selector = selector r:SetProperty(name, value) r.Parent = parent return r end
rule("Frame >> .a", "ZIndex", 7, rule("::UICorner", "CornerRadius", UDim.new(0, 9), sheet)) rule("Frame.a", "ZIndex", 5, sheet)
frame:AddTag("a") frame.Parent, sheet.Parent, link.StyleSheet, link.Parent, gui.Parent = gui, gui, sheet, gui, game.Players.LocalPlayer.PlayerGui
task.wait(.3) local z = frame:GetStyled("ZIndex") gui:Destroy() return z""", timeout=20)
    check(r["values"] == [5], "style rules that end ordinary Studio leave the player and its other rules alone", r)


def cut_texts(h):
    """Ordinary Studio closes here: as it cuts such a text, it can lose the only row and write over other memory."""
    r = h("run", on="client", code="""local gui, high = Instance.new("ScreenGui"), 0 gui.Parent = game.Players.LocalPlayer.PlayerGui
for round = 1, 2 do for width = 92, 240, 4 do
    local l = Instance.new("TextLabel") l.Size, l.Text, l.TextSize, l.RichText = UDim2.fromOffset(width, 34), "שלום abc עולם", 20, true
    l.TextWrapped, l.TextTruncate, l.Parent = true, Enum.TextTruncate.SplitWord, gui
end task.wait(.5) for _, l in gui:GetChildren() do high = math.max(high, l.TextBounds.Y) l:Destroy() end end
gui:Destroy() return high""", timeout=20)
    check(r["values"] == [60], "a text with words in both directions can be cut at every width", r)


def turned_drag(h):
    """Ordinary Studio closes here: a drag in the space of a reference that nobody has set."""
    at = h("run", on="client", code="""local box, d = Instance.new("Frame"), Instance.new("UIDragDetector") _G.held = Instance.new("ScreenGui")
_G.held.DisplayOrder, box.AnchorPoint, box.Position, box.Size = 9, Vector2.one / 2, UDim2.fromScale(.5, .5), UDim2.fromOffset(60, 60)
d.DragStyle, d.DragSpace = Enum.UIDragDetectorDragStyle.Scriptable, Enum.UIDragDetectorDragSpace.Reference
d:SetDragStyleFunction(function() return UDim2.new(), 30 end) d.Parent, box.Parent, _G.held.Parent = box, _G.held, game.Players.LocalPlayer.PlayerGui
task.wait(.1) local size = workspace.CurrentCamera.ViewportSize return size.X // 2, size.Y // 2""")["values"]
    h("input", on="client", events=[{"state": "move", "at": at}, {"wait": .1}, {"mouse": "left", "state": "down", "at": at}, {"state": "move", "at": [at[0] + 9, at[1]]}, {"mouse": "left", "state": "up", "at": [at[0] + 9, at[1]]}])
    r = h("run", on="client", code="local turned = _G.held.Frame.Rotation _G.held:Destroy() return turned")["values"]; check(r == [30], "a drag turns an object in the space of a reference that is not there", r)


def kept_union(h):
    """Ordinary Studio closes here: it looks for the mesh of a union that Roblox keeps, which an undo has just taken out of the game."""
    r = h("run", code="""local u, h = game.ServerStorage.Kept, game:GetService("ChangeHistoryService")
task.wait() h:SetEnabled(false) h:SetEnabled(true)
u.Parent = nil h:SetWaypoint("before") u.Parent = workspace u.FluidFidelity = Enum.FluidFidelity.UsePreciseGeometry
h:SetWaypoint("union") h:Undo() h:SetEnabled(false) h:ResetWaypoints()
task.wait(.5) return u.Parent == nil""", timeout=20)
    check(r["values"] == [True], "an undo can take away a union whose shape for the air Studio is about to make", r)


def modal_buttons(h):
    """Ordinary Studio closes here: a script takes modal buttons away when it hears where they are, and with the mouse locked Studio is just going through them."""
    r = h("run", on="client", code="""local run, mouse, screen, heard = game:GetService("RunService"), game:GetService("UserInputService"), Instance.new("ScreenGui"), 0
screen.Parent = game.Players.LocalPlayer.PlayerGui run:BindToRenderStep("lock", 9999, function() mouse.MouseBehavior = Enum.MouseBehavior.LockCenter end)
for i = 1, 60 do
    for i = 1, 4 do
        local b = Instance.new("ImageButton") b.Modal, b.Size, b.Position, b.Parent = true, UDim2.fromOffset(50, 50), UDim2.fromOffset(60 * i, 0), screen
        b:GetPropertyChangedSignal("AbsoluteSize"):Connect(function() heard += 1 screen:ClearAllChildren() end)
    end
    run.Heartbeat:Wait() for _, b in screen:GetChildren() do b.Size += UDim2.fromOffset(1, 1) end run.Heartbeat:Wait()
end
run:UnbindFromRenderStep("lock") mouse.MouseBehavior = Enum.MouseBehavior.Default screen:Destroy() return heard > 0""", timeout=20)
    check(r["values"] == [True], "a script can take modal buttons away while the mouse is locked", r)


def moved_text(h):
    """A text wider than its box moves along with the cursor as it is drawn, and a click finds the letter there."""
    at = h("run", on="client", code="""local box = Instance.new("TextBox") _G.held = Instance.new("ScreenGui") _G.held.Name = "Held" _G.held.DisplayOrder, _G.held.IgnoreGuiInset = 9, true
box.AnchorPoint, box.Position, box.Size, box.TextXAlignment = Vector2.one / 2, UDim2.fromScale(.5, .5), UDim2.fromOffset(60, 30), Enum.TextXAlignment.Left
box.Text, box.ClearTextOnFocus, box.Parent, _G.held.Parent = ("word "):rep(20), false, _G.held, game.Players.LocalPlayer.PlayerGui
box:CaptureFocus() task.wait(.2) local size = workspace.CurrentCamera.ViewportSize return size.X // 2 - 20, size.Y // 2""")["values"]
    h("input", on="client", events=[{"state": "move", "instance_path": "LocalPlayer.PlayerGui.Held.TextBox"}, {"mouse": "left", "at": at}])
    r = h("run", on="client", code="local at = _G.held.TextBox.CursorPosition _G.held:Destroy() return at")["values"]; check(80 < r[0] < 100, "a click finds its letter in a text that has moved with the cursor", r)


def board_text(h):
    """The letters of a scaled text are as big as they fit on a billboard that is drawn, and a whole number elsewhere."""
    r = h("run", on="client", code="""local cam, part, gui, screen, heard = workspace.CurrentCamera, Instance.new("Part"), Instance.new("BillboardGui"), Instance.new("ScreenGui"), 0
local kind = cam.CameraType cam.CameraType = Enum.CameraType.Scriptable
part.Anchored, part.CFrame, part.Parent = true, cam.CFrame * CFrame.new(0, 0, -12), workspace
gui.Size, gui.Adornee, gui.AlwaysOnTop, gui.Parent, screen.Parent = UDim2.fromOffset(300, 200), part, true, game.Players.LocalPlayer.PlayerGui, game.Players.LocalPlayer.PlayerGui
local function text(shown)
    local t = Instance.new("TextLabel") t.Size, t.TextScaled, t.Text, t.Visible, t.Parent = UDim2.fromOffset(100, 85), true, "one two three four", shown, gui return t
end
local seen, unseen, sizes = text(true), text(false), {}
local function size(t) table.insert(sizes, math.round(t.TextBounds.X * 100) / 100) end
task.wait(.3) size(seen) size(unseen) seen:GetPropertyChangedSignal("TextBounds"):Connect(function() heard += 1 end)
seen.Parent, unseen.Visible = screen, true task.wait(.3) size(seen) size(unseen)
gui.Parent, gui.PlayerToHideFrom = part, game.Players.LocalPlayer
local hidden = text(true) size(hidden) task.wait(.1)
part.Parent = nil task.wait(.1)
part.Parent, gui.PlayerToHideFrom = workspace, nil task.wait(.3) size(hidden)
cam.CameraType = kind part:Destroy() gui:Destroy() screen:Destroy() return sizes, heard""", timeout=20)
    check(r["values"] == [[86.39, 88, 88, 86.39, 88, 86.39], 0], "a scaled text is fitted as it is drawn, even after its billboard leaves and returns", r)


def surface_layout(h):
    """What is on a part is laid out in each frame in which the camera sees it, and what it does not see only when somebody asks."""
    # A character that comes takes the camera.
    r = h("run", on="client", code="""local cam, me, heard = workspace.CurrentCamera, game.Players.LocalPlayer, {0, 0} local guis = me.PlayerGui
if game.Players.CharacterAutoLoads and not me.Character then me.CharacterAdded:Wait() task.wait(.2) end
local kind = cam.CameraType cam.CameraType = Enum.CameraType.Scriptable
local function surface(k, at)
    local part, gui, list, row = Instance.new("Part"), Instance.new("SurfaceGui"), Instance.new("UIListLayout"), Instance.new("Frame")
    part.Anchored, part.Size, part.CFrame, part.Parent = true, Vector3.new(12, 9, 1), cam.CFrame * at, workspace
    gui.Face, gui.Adornee, gui.CanvasSize = Enum.NormalId.Back, part, Vector2.new(400, 300)
    row.Size, row.Active, row.Parent, list.Parent, gui.Parent = UDim2.fromOffset(400, 100), true, gui, gui, guis
    list:GetPropertyChangedSignal("AbsoluteContentSize"):Connect(function() heard[k] += 1 end)
    return row, part, gui
end
local seen, part, gui = surface(1, CFrame.new(0, 0, -12)) local unseen, other, behind = surface(2, CFrame.new(0, 0, 12) * CFrame.Angles(0, math.pi, 0))
local middle = cam.ViewportSize / 2 - game:GetService("GuiService"):GetGuiInset()
local function found() return table.find(guis:GetGuiObjectsAtPosition(middle.X, middle.Y), seen) ~= nil end
task.wait(.3) local before = found() seen.Size, unseen.Size = UDim2.fromOffset(400, 200), UDim2.fromOffset(400, 200)
task.wait(.3) local after = found() cam.CameraType = kind for _, x in {part, gui, other, behind} do x:Destroy() end return heard[1], heard[2], before, after""", timeout=20)
    check(r["values"] == [2, 1, False, True], "an interface on a part is laid out while the camera sees it", r)


def server_hits(h):
    """A server draws no player's interface, so it finds nothing of one at a point. The player's own script does."""
    r = [h("run", on=on, code="""local guis = game.Players:GetPlayers()[1].PlayerGui local gui, box = Instance.new("ScreenGui"), Instance.new("Frame")
box.Size, box.Parent, gui.Parent = UDim2.fromScale(1, 1), gui, guis
task.wait(.3) local found = table.find(guis:GetGuiObjectsAtPosition(100, 100), box) ~= nil gui:Destroy() return found""", timeout=20)["values"] for on in ("server", "client")]
    check(r == [[False], [True]], "a player's interface is at a point for the player's scripts, not for the server's", r)


def hidden_selection(h):
    """Only a frame notices that the selected object is hidden with its parent."""
    r = h("run", on="client", code="""local gui, box, a, b = Instance.new("ScreenGui"), Instance.new("Frame"), Instance.new("TextButton"), Instance.new("TextButton")
box.Size, a.Size, b.Size, b.Position = UDim2.fromOffset(200, 100), UDim2.fromOffset(80, 30), UDim2.fromOffset(80, 30), UDim2.fromOffset(300, 60)
a.Parent, b.Parent, box.Parent, gui.Parent = box, gui, gui, game.Players.LocalPlayer.PlayerGui
local guis = game:GetService("GuiService") task.wait(.2) guis.SelectedObject = a task.wait(.2) local first = guis.SelectedObject == a
box.Visible = false task.wait(.5) local second = guis.SelectedObject == b guis.SelectedObject = nil gui:Destroy() return first, second""", timeout=20)
    check(r["values"] == [True, True], "when a parent hides the selected button, another one is selected", r)


def left_place(h):
    """A test ends while Studio still makes texture packs for it. Its place goes all the same, with 100 MB here."""
    before = private_mb(h)
    h("play", mode="solo", timeout=15)
    h("run", on="client", code="""game:SetAttribute('Big', string.rep('x', 1e8))
for i = 6000001, 6000080 do
    local look = Instance.new('SurfaceAppearance', Instance.new('MeshPart', workspace))
    look.ColorMap, look.NormalMap = 'rbxassetid://' .. i, 'rbxassetid://' .. 1000 + i
end
task.wait(.3)""")
    h("stop")
    back_at_rest(h, before, "a test that ends while textures load leaves no place behind")


def headset(h, root):
    """VR with a simulated headset, before and after a picture, and its hands."""
    devices = "game:GetService('StudioDeviceSimulatorService')"; h("run", code=f"{devices}:SetDeviceAsync('meta_quest_3')")
    try:
        h("play", mode="solo", timeout=90); h("wait", until="game:GetService('VRService').VREnabled", timeout=20)
        h("capture", path=str(root / "headset.png"), timeout=60); h("wait", seconds=.5)
        h("input", events=[{"controller": "Quest3"}, {"part": "RightHand", "at": [.5, -.25, -1.5], "turn": [0, 90, 0]}, {"wait": .3}])
        v = h("run", code="""local V = game:GetService('VRService') local at = V:GetUserCFrame(Enum.UserCFrame.RightHand) local _, turn = at:ToOrientation()
return V.VREnabled, V:GetUserCFrameEnabled(Enum.UserCFrame.LeftHand), at.X, at.Y, at.Z, math.round(math.deg(turn))""")["values"]
        check(v == [True, True, .5, -.25, -1.5, 90], "VR is on with a simulated headset, also after a picture, and a hand goes where it is put", v); h("stop")
    finally: h("run", on="edit", code=f"{devices}:StopSimulationAsync()")


def long_plugin(h):
    """Studio asks about a busy plugin after ten seconds. Give Yes time to arrive on the second try."""
    r = h("press", id="Work", timeout=90); q = r.get("question", {"answers": [], "text": ""}); late = h.refused("run", code="return 1", timeout=.3)
    check(q.get("running") is True and [a["text"] for a in q["answers"]] == ["Yes", "No"] and "Given" in q["text"] and "Given" in late, "Studio asks whether to stop a plugin that works on, and a request that waits for it says so", r, late)
    done = "return workspace:GetAttribute('Worked')"; n = h("run", code=done, timeout=90)["values"]; r = h("plugins")
    check(n == [1] and "question" not in r, "a plugin that gets done takes the question with it", n, r)
    h("press", id="Work", timeout=90); h("press", id="Yes"); n = h("run", code=done, timeout=90)["values"]; check(n == [1], "Yes stops the plugin", n)
    q = h("press", id="Work", timeout=90).get("question"); check(q, "Studio asks again the next time", q); h("press", id="Yes")


def asked_stop(h):
    """A Stop comes while Studio still asks whether to stop a plugin of the test."""
    h("play", mode="solo", timeout=60); r = h("press", id="Work", on="server", timeout=90)
    try: h("stop", timeout=8); why = None
    except RuntimeError as e: why = str(e)
    check("question" in r and why is None and "question" not in h("plugins", timeout=60), "a Stop ends a test while Studio asks about its plugin, and the question goes", why, r)


def local_secrets(h):
    """Only Studio and the local HTTP endpoint see the value, including after a domain change."""
    came = []
    class Web(BaseHTTPRequestHandler):
        def do_GET(self): came.append(self.path); self.send_response(200); self.end_headers()
        def log_message(self, *_): pass
    def names(**changes):
        rows = h("secrets", timeout=30, **changes)["secrets"]
        check(all(set(row) == {"name", "domain"} for row in rows), "only names and domains come back")
        return {s["name"]: s["domain"] for s in rows}
    before = names(); name = f"renium check {h.p.pid}"
    while name in before: name += "x"
    find = f"local H = game:GetService('HttpService') local ok, s = pcall(H.GetSecret, H, '{name}') if not ok then return s end"
    def found():
        h("play", mode="run")
        try: return h("run", on="server", code=find + f" return tostring(s), H:RequestAsync({{Url = s:AddPrefix('http://localhost:{web.server_port}/')}}).StatusCode", timeout=20)["values"]
        finally: h("stop")
    why = h.refused("secrets", set=dict(name=name, value="a=1&b"))
    check(why and "a=1&b" not in why, "a malformed request does not echo the secret")
    with ThreadingHTTPServer(("127.0.0.1", 0), Web) as web:
        threading.Thread(target=web.serve_forever, daemon=True).start()
        try:
            names(set=[dict(name=name, value="a=1&b", domain="example.com")])
            try:
                there = names(set=[dict(name=name, domain="*")]); got = found()
                check(there == before | {name: "*"} and got == [f"Secret({name})", 200] and came == ["/a=1&b"], "a test's server sends a local secret", got)
                edited = h("run", on="edit", code=find + " return 'found'")["values"]
                check("Can't find secret" in edited[0], "Edit has no secrets", edited)
            finally: left = names(remove=[name])
            got = found(); check(left == before and "Can't find secret" in got[0], "a removed secret is gone", got)
        finally: web.shutdown()


def long_command(h):
    """A command that never pauses keeps Edit busy for ten seconds, on the Mac also as long as somebody waits for it."""
    h.refused("run", code="while true do end", timeout=1); r = h("run", code="return 2", timeout=40)["values"]
    check(r == [2], "a command gets its turn behind one without end", r)


def expired_run(h):
    check("already running" in h.refused("prepare"), "prepare cannot start work during a test")
    error = h.refused("wait", on="server", until="true", timeout=0)
    check("timed out" in error, "an expired wait got no result from the server", error)
    error = h.refused("wait", until="false", timeout=1)
    check("still not true" in error, "wait reports the false results it received", error)
    for on in ("client", "server"):
        h.refused("run", on=on, code="workspace:SetAttribute('TooLate', true)", timeout=0)
    probe = "return game:GetService('RunService'):IsServer(), workspace:GetAttribute('TooLate') or false"
    views = [h("run", on=on, code=probe)["values"] for on in ("client", "server")]
    check(views == [[False, False], [True, False]], "an expired request runs no code and leaves the next commands on the right sides", views)


def bare_hands(h):
    """Studio puts the head, the hands and the floor at the origin in every frame without a headset."""
    off = h("run", on="client", code="local off = {} for _, part in Enum.UserCFrame:GetEnumItems() do if game:GetService('VRService'):GetUserCFrame(part) ~= CFrame.identity then table.insert(off, part.Name) end end return #off, table.concat(off, ' ')")["values"]
    check(off == [0, ""], "without a headset its parts are at the origin", off)


def test_settings(h, on):
    flags = h("run", on=on, code="""return type(game:GetFastFlag("EnableAudioActivityMonitor")),
type(game:GetFastInt("AudioEqualizerEditorAnalyzerResolution")), type(game:GetFastString("AssistantMeshGenImageGenModelOverride")),
type(game:GetFastFlag("PluginLoaderAddMultipleButtonInfos")), (pcall(game.GetFastFlag, game, "ActivityHistoryCompactUI")),
(pcall(game.GetFastFlag, game, "EnableHotModuleReplacement")), (pcall(game.GetFastFlag, game, "EnableLegacyChatDeprecation"))""")["values"]
    check(flags == ["boolean", "number", "string", "boolean", False, False, False], f"Studio exposes only test settings on the {on}", flags)


def left_object(h):
    # Luau looks LEFT.Name up while it loads the second command. On the Mac Studio went on asking
    # that command for its script after Stop had taken it along.
    h("run", on="server", code="LEFT = Instance.new('Folder')")
    r = h("run", on="server", code="return LEFT.Name")["values"]
    check(r == ["Folder"], "a command reads an object that an earlier one left", r)


def out_of_place(h):
    """What a game's script takes out of the place, or asks without one. Each of these ended the engine."""
    for on in ("server", "client"):
        r = h("run", on=on, code="""local taken = 0
for _, class in {'WorldModel', 'SkateboardController', 'VehicleController'} do
    local x, s = Instance.new(class), nil
    s = workspace.DescendantAdded:Connect(function(d) if d == x then s:Disconnect() taken += 1 x.Parent = nil end end)
    x.Parent = workspace task.wait(.1) x:Destroy()
end
return taken""")["values"]
        check(r == [3], f"a handler can take out what steps with the physics while it comes in, on the {on}", r)
        r = h("run", on=on, code="""local put = 0
for _, from in {'nowhere', 'inside'} do for _, way in {'out', 'destroy', 'clear'} do
    local top, a, b, w, s = Instance.new('Folder'), Instance.new('Folder'), Instance.new('Folder'), Instance.new('WorldModel'), nil
    Instance.new('Part', w) a.Parent, b.Parent, w.Parent, top.Parent = top, a, if from == 'inside' then b else nil, workspace
    s = workspace.DescendantRemoving:Connect(function(d) if d == b then s:Disconnect() put += 1 w.Parent = a end end)
    if way == 'out' then a.Parent = nil elseif way == 'destroy' then a:Destroy() else top:ClearAllChildren() end
    task.wait(.05) w:Destroy() top:Destroy()
end end
return put""")["values"]
        check(r == [6], f"a handler can put a WorldModel into something that is leaving the place, on the {on}", r)
        r = h("run", on=on, code="""local put = 0
for _, way in {'out', 'destroy', 'clear'} do
    local top, a, w, last, s = Instance.new('Folder'), Instance.new('Folder'), Instance.new('WorldModel'), Instance.new('Folder'), nil
    Instance.new('Part', w) w.Parent, last.Parent, a.Parent = a, a, top
    s = top.DescendantRemoving:Connect(function(d) if d == last then s:Disconnect() put += 1 top.Parent = workspace end end)
    if way == 'out' then a.Parent = nil elseif way == 'destroy' then a:Destroy() else top:ClearAllChildren() end
    task.wait(.05) w:Destroy() top:Destroy()
end
task.wait(.1) return put""")["values"]
        check(r == [3], f"a handler can put what something leaves into the place, on the {on}", r)
        r = h("run", on=on, code="""local put = 0
for _, deep in {false, true} do
    local w, a, s = Instance.new('WorldModel'), Instance.new('Folder'), nil
    local x = if deep then a else w
    Instance.new('Part', w) w.Parent = if deep then a else nil
    s = workspace.ChildAdded:Connect(function(c) if c == x then s:Disconnect() put += 1 x.Parent = nil end end)
    x.Parent = workspace task.wait(.05) w:Destroy() a:Destroy()
end
task.wait(.1) return put""")["values"]
        check(r == [2], f"a handler can take a new child out before it has heard that it came in, on the {on}", r)
        r = h("run", on=on, timeout=60, code="""local rs, rounds = game:GetService('ReplicatedStorage'), 1200
for i = 1, rounds do
    local r = Random.new(i)
    local function any(n) return r:NextInteger(1, n) end
    local all, on, deep, left = {}, {}, 0, 60
    for k = 1, 3 + any(9) do
        all[k] = Instance.new(any(5) < 3 and 'WorldModel' or 'Folder')
        if all[k]:IsA('WorldModel') then Instance.new('Part', all[k]) end
    end
    local function move()
        local x, k = all[any(#all)], any(10)
        if any(20) == 1 then x:ClearAllChildren() else x.Parent = if k < 3 then workspace elseif k < 5 then nil elseif k == 5 then rs else all[any(#all)] end
    end
    local often = any(9) / 10
    local function hears(x)
        for _, e in {'AncestryChanged', 'DescendantAdded', 'DescendantRemoving', 'ChildAdded', 'ChildRemoved'} do
            if any(3) == 1 and (x ~= workspace or e ~= 'AncestryChanged') then
                on[#on + 1] = x[e]:Connect(function()
                    if deep > 4 or left == 0 or r:NextNumber() > often then return end
                    deep += 1 left -= 1 pcall(move) if any(4) == 1 then pcall(move) end deep -= 1
                end)
            end
        end
    end
    for _, x in all do pcall(move) hears(x) end hears(workspace)
    for _ = 1, 1 + any(7) do deep = 0 pcall(move) end
    for _, c in on do c:Disconnect() end
    for _, x in all do pcall(function() x.Parent = nil end) end for _, x in all do x:Destroy() end
    if i % 50 == 0 then task.wait() end
end
task.wait(.2) return rounds""")["values"]
        check(r == [1200], f"handlers can move anything about while something moves, on the {on}", r)
        r = h("run", on=on, code="""local a, b, x, y, z, ok, e = Instance.new('Folder'), Instance.new('Folder'), Instance.new('Folder'), Instance.new('Folder'), Instance.new('Folder'), nil, nil
z.Parent, x.Parent, y.Parent, a.Parent, b.Parent = x, a, b, workspace, workspace
a.DescendantRemoving:Once(function() ok, e = pcall(function() y.Parent = z end) end)
x.Parent = y local r = {ok, e, x.Parent == y, y.Parent == b, z:FindFirstAncestorOfClass('Model') == nil} a:Destroy() b:Destroy() return r""")["values"][0]
        check(r[0] is False and "circular reference" in r[1] and r[2:] == [True, True, True], f"a handler cannot put the new parent into what is on its way there, on the {on}", r)
        r = h("run", on=on, timeout=60, code="""local there, hears, once, waits = 0, 0, 0, 0
for _ = 1, 40 do
    local m = Instance.new('Model', game.ReplicatedStorage)
    local h, p = Instance.new('Humanoid', m), Instance.new('Part', m)
    h.Touched:Connect(function() end) h.Parent = nil
    if p:FindFirstChildOfClass('TouchTransmitter') then there += 1 end
    p.ChildRemoved:Connect(function() hears += 1 end) p.ChildRemoved:Once(function() once += 1 end)
    task.spawn(function() p.ChildRemoved:Wait() waits += 1 m:Destroy() end)
end
local t = os.clock()
while waits < 40 and os.clock() - t < 30 do local g = {} for k = 1, 4000 do g[k] = {k, tostring(k)} end task.wait() end
return there, hears, once, waits""")["values"]
        check(r == [40] * 4, f"scripts hear once of what an object takes along that Luau cleans up, on the {on}", r)
        r = h("run", on=on, code="""local c = Instance.new('Camera') c.CameraType = Enum.CameraType.Scriptable
c:Interpolate(CFrame.new(0, 5, 0), CFrame.new(0, 0, 9), .1) task.wait(.2) return c.Parent == nil""")["values"]
        check(r == [True], f"a camera outside the place can be asked to move, on the {on}", r)
        r = h("run", on=on, code="return pcall(workspace.Blockcast, workspace, CFrame.new(0, 9, 0), Vector3.new(-1e9, -1e9, -1e9), Vector3.new(0, -20, 0))")["values"]
        check(r[0] is False and "Invalid size" in r[1], f"a block of a size below nothing is refused at once, on the {on}", r)
        r = h("run", on=on, code="return pcall(workspace.IsRegion3Empty, workspace, Region3.new(Vector3.new(1e8, 1e8, 0), Vector3.new(1e9, 1e9, 1)))")["values"]
        check(r[0] is False and "too large" in r[1], f"a region across the whole space is refused at once, on the {on}", r)
        r = h("run", on=on, code="""local V = Vector3.new local across = Region3.new(V(-1e9, -1e9, -1e9), V(0 / 0, 0, 0))
return pcall(workspace.Terrain.ReplaceMaterial, workspace.Terrain, across, 4, Enum.Material.Rock, Enum.Material.Air)""")["values"]
        check(r[0] is False and "too large" in r[1], f"terrain across the whole space is refused at once if a side is no number, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local V, path = Vector3.new, game.PathfindingService:CreatePath() local function ask(...) local ok, e = pcall(path.ComputeAsync, path, ...) return if ok then path.Status.Name else e end
return ask(V(0, 5, 0), V(1e6, 0 / 0, 0)), ask(V(0 / 0, 5, 1e5), V(0, 5, 0)), ask(V(2097151, 5, 0), V(2097153, 5, 0)), ask(V(0, 5, 0), V(5000, 5, 0))""")["values"]
        check(r[:3] == ["NoPath"] * 3 and "path request is too long" in r[3], f"there is no way across the whole space at once if a side is no number, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local ground = Instance.new('Folder', workspace)
local function block(x, z, w, h, d) local p = Instance.new('Part', ground) p.Anchored, p.Size, p.Position = true, Vector3.new(w, h, d), Vector3.new(x, 500 + h / 2, z) end
block(0, 0, 100, 1, 100) for x = -40, 40, 10 do for z = -40, 40, 10 do block(x, z, 4, 20, 4) end end task.wait(.5)
local path = game.PathfindingService:CreatePath({Costs = {Plastic = 0 / 0}})
path:ComputeAsync(Vector3.new(0, 503, -47), Vector3.new(0, 503, 47)) ground:Destroy() return path.Status.Name""")
        check(r["values"] == ["Success"], f"a way over ground whose cost is no number, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local V, ground, ends, told = Vector3.new, Instance.new('Folder', workspace), {}, 0
for i = 1, 2 do local p, a = Instance.new('Part', ground), Instance.new('Attachment') p.Anchored, p.Size, p.Position = true, V(20, 1, 20), V(i * 50, 500, 0) a.Position, a.Parent = V(if i == 1 then 8 else -8, 1, 0), p ends[i] = a end
local link = Instance.new('PathfindingLink') link.Attachment0, link.Attachment1 = ends[1], ends[2]
local heard = workspace.DescendantAdded:Connect(function(x) if x == link then told += 1 x.Label, x.IsBidirectional = 'Jump', false end end)
link.Parent = ground local at_once = told task.wait(.5) heard:Disconnect()
local function way(cost, from, to) local path = game.PathfindingService:CreatePath({Costs = {Jump = cost}}) path:ComputeAsync(V(from, 503, 0), V(to, 503, 0)) return path.Status.Name end
local there, shut, back = way(1, 50, 100), way(math.huge, 50, 100), way(1, 100, 50) ground:Destroy() return at_once, there, shut, back""")
        check(r["values"] == [1, "Success", "NoPath", "NoPath"], f"a script names a PathfindingLink as it comes into the place, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local model, parts, told = Instance.new('Model'), {}, 0
for i, name in {'HumanoidRootPart', 'Torso', 'Head', 'Handle'} do local p = Instance.new('Part') p.Name, p.Anchored, p.Position, p.Parent, parts[name] = name, true, Vector3.new(0, 500 + 2 * i, 0), model, p end
local hat, human, handle = Instance.new('Accessory', model), Instance.new('Humanoid', model), parts.Handle handle.Parent = hat
for _, name in {'Head', 'Handle'} do Instance.new('Attachment', parts[name]).Name = 'HatAttachment' end
local heard = workspace.DescendantAdded:Connect(function(x) if x:IsA('JointInstance') and x.Parent == handle then told += 1 human.Parent = nil end end)
model.Parent = workspace local out = human.Parent == nil for i = 1, 3 do human.Parent = model human.Parent = nil end heard:Disconnect()
human.Parent = model task.wait(.3) local welds, state = 0, human:GetState().Name for _, x in handle:GetChildren() do if x:IsA('JointInstance') then welds += 1 end end
local at = human.RootPart == parts.HumanoidRootPart model:Destroy() return told, out, at, welds, state""")["values"]
        check(r[0] > 0 and r[1:4] == [True, True, 1] and r[4] != "None", f"a script takes a character out as it gets its hat, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local gui, calls = Instance.new('ScreenGui'), 0 gui.Parent = if game:GetService('RunService'):IsRunning() and game.Players.LocalPlayer then game.Players.LocalPlayer.PlayerGui else game.StarterGui
for _, class in {'UIListLayout', 'UIGridLayout', 'UIPageLayout', 'UITableLayout'} do
    local frame, layout = Instance.new('Frame', gui), Instance.new(class) frame.Size, layout.SortOrder = UDim2.fromOffset(200, 100), Enum.SortOrder.Custom
    for i = 1, 20 do local x = Instance.new('Frame', frame) x.Name, x.Size = tostring(i * 7 % 20), UDim2.fromOffset(9, 9) end
    layout:SetCustomSortFunction(function(x, y) calls += 1 if calls % 3 == 0 then x.Parent = gui x.Parent = frame end return x.Name < y.Name end)
    layout.Parent = frame task.wait() Instance.new('Frame', frame) frame.Size = UDim2.fromOffset(100, 50) task.wait() frame:Destroy()
end
gui:Destroy() return calls""")["values"]
        check(r[0] > 0, f"a layout's sort function can move what it sorts, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local gui, all, told = Instance.new('ScreenGui'), {}, 0 gui.Parent = if game:GetService('RunService'):IsRunning() and game.Players.LocalPlayer then game.Players.LocalPlayer.PlayerGui else game.StarterGui
local frame = Instance.new('Frame', gui) frame.Size = UDim2.fromOffset(200, 100)
for i = 1, 30 do
    local q = Instance.new('StyleQuery') q:SetConditions({MinSize = Vector2.new(1, 1)}) all[i] = q
    q:GetPropertyChangedSignal('IsActive'):Connect(function() told += 1 for j = i, math.min(i + i % 3, 30) do all[j].Parent = nil end end) q.Parent = frame
end
task.wait(.3) local left = #frame:GetChildren() gui:Destroy() return told, left""")["values"]
        check(on == "server" or r[0] > 0 and r[1] < 30, f"a script can take a style query out as it hears it switch, on the {on}", r)
        r = h("run", on=on, timeout=30, code="""local told = {}
for _, way in {'synchronize', 'desynchronize'} do
    local actor, s, label = Instance.new('Actor'), Instance.new('Script'), Instance.new('TextLabel')
    label.Name, label.Size, label.Parent, s.RunContext, s.Parent = 'Label', UDim2.fromOffset(60, 20), actor, Enum.RunContext.""" + on.title() + """, actor
    s.Source = [[local label, told, all = script.Parent.Label, {own = 0}, {}
label.Changed:Connect(function(name) told[name] = (told[name] or 0) + 1 end) label:GetPropertyChangedSignal('TextFits'):Connect(function() told.own += 1 end)
for i = 1, 20 do
    label.Text = if i % 2 == 0 then 'a' else string.rep('long ', 40)
    task.]] .. way .. [[() table.insert(all, label.TextFits) table.insert(all, label.TextBounds.X > 60) task.synchronize()
end
task.wait() script.Parent:SetAttribute('Told', game:GetService('HttpService'):JSONEncode({told, all}))]]
    actor.Parent = workspace local t = os.clock() while not actor:GetAttribute('Told') and os.clock() - t < 9 do task.wait() end
    table.insert(told, tostring(actor:GetAttribute('Told'))) actor:Destroy()
end
return told""")["values"][0]
        check(r[0] == r[1] and '"TextFits":19' in r[0], f"what a text's reader changes in parallel is told as in step, on the {on}", r)
    r = h("run", on="client", timeout=30, code="""local gui = Instance.new('ScreenGui', game.Players.LocalPlayer.PlayerGui)
gui.ResetOnSpawn = false
local frame = Instance.new('Frame', gui)
for _, class in {'TextLabel', 'TextButton', 'TextBox'} do
    local x = Instance.new(class, frame) x.Text, x.TextWrapped = 'Open menu now', true
end
for i = 1, 4 do
    local actor, s = Instance.new('Actor', gui), Instance.new('LocalScript')
    s.Source = [[local gui, buttons = script.Parent.Parent, {}
local shared = gui.Frame:GetChildren()
local stats = game:GetService('Stats')
for i = 1, 24 do buttons[i] = Instance.new('TextButton', gui) buttons[i].Text = 'Open menu' end
for frame = 1, 30 do
    task.wait()
    for _, button in buttons do button.Size = UDim2.fromOffset(120 + frame, 36) end
    for _, x in shared do x.Size = if frame % 2 == 0 then UDim2.fromOffset(180, 48) else UDim2.fromOffset(20, 8) end
    task.desynchronize()
    for _, x in shared do
        local wide = x.Size.X.Offset == 180
        assert(x.TextFits == wide and (x.TextBounds.X > 40) == wide)
    end
    for _, button in buttons do assert(button.TextBounds.X > 0) end
    assert(stats.DataReceiveKbps >= 0 and stats.DataSendKbps >= 0)
    assert(stats.PhysicsReceiveKbps >= 0 and stats.PhysicsSendKbps >= 0)
    task.synchronize()
end
script.Parent:Destroy()]]
    s.Parent = actor
end
local t = os.clock()
repeat task.wait() until not gui:FindFirstChildOfClass('Actor') or os.clock() - t > 9
local count = #gui:GetChildren() gui:Destroy() return count""")["values"]
    check(r == [97], "four Actors can read network rates and measure separate and shared text in parallel", r)
    r = h("run", on="server", timeout=30, code="""local pack = string.pack
local function chunk(name, data) return pack('<c4I4I4I4', name, 0, #data, 0) .. data end
local function read(class, properties)
    local model = '<roblox!\\x89\\xFF\\r\\n\\x1A\\n' .. pack('<I2I4I4I8', 0, 1, 1, 0) .. chunk('INST', pack('<I4s4BI4>I4', 0, class, 0, 1, 0))
    for name, data in properties do model ..= chunk('PROP', pack('<I4s4Bs4', 0, name, 1, data)) end
    model ..= chunk('PRNT', pack('<BI4>I4I4', 0, 1, 0, 1)) .. chunk('END\\0', '</roblox>')
    return game:GetService('SerializationService'):DeserializeInstancesAsync(buffer.fromstring(model))[1]
end
local function markers(data) return read('MarkerCurve', {ValuesAndTimes = data}).Length end
local none, name = pack('<I4I4', 1, 0), pack('<I4I4I4', 1, 1, 0x7FFFFFFF)
local rig = pcall(read, 'AnimationRigData', {name = name, label = none, parent = none, transform = none, preTransform = none, postTransform = none})
return markers(pack('<I4I4c8I4I4ff', 0, 8, 'one\\0two\\n', 1, 2, 0, 1)), markers(pack('<I4I4c8', 0, 8, 'one\\0two\\0')),
    select(2, pcall(read, 'Folder', {AttributesSerialize = pack('<I4s4BI4', 1, 'a', 23, 0x10000000)})), rig""")["values"]
    check(r[:2] == [2, 0], "a marker curve whose names never end is empty, as other damaged ones are", r)
    check("exceeds remaining" in str(r[2]) and len(r) == 4, "a damaged attribute or animation rig is refused before Studio makes room for it", r)
    r = h("run", on="client", code="""local p, S = Instance.new('AudioPlayer'), game:GetService('SoundService')
p.Parent = S local id = p:Play(S:GetMixerTime() + 60) return p:Cancel(-1), p:Cancel(-2), p:Cancel(id), p:Cancel(id), p:Cancel(-1)""")["values"]
    check(r == [False, False, True, False, False], "a planned sound is cancelled by its own number alone", r)
    r = h("run", on="server", code="return pcall(function() game:GetService('ScriptProfilerService'):ClientRequestData(nil) end)")["values"]
    check(r[0] is False and "must be a valid Player" in r[1], "the script profiler tells a script that no player is none", r)
    r = h("run", on="client", code="""local T, p, at = workspace.Terrain, Instance.new('Part'), Vector3.new(600, 0, 600)
T:FillBall(at, 24, Enum.Material.Grass) p.Anchored, p.Size, p.Position, p.Parent = true, Vector3.new(4, 4, 4), at + Vector3.new(0, 25, 0), workspace
for i = 1, 30 do task.wait() end local r = {workspace:ArePartsTouchingOthers({T}), workspace:ArePartsTouchingOthers({p})}
p:Destroy() T:FillBall(at, 30, Enum.Material.Air) return r""")["values"][0]
    check(r == [True, True], "the terrain can be asked whether a part touches it, and answers as the part does", r)
    r = h("run", on="client", code="""local gui, sheet, link = Instance.new('ScreenGui'), Instance.new('StyleSheet'), Instance.new('StyleLink')
local frame = Instance.new('Frame', gui) local first = Instance.new('Folder', frame)
sheet.Parent, link.StyleSheet, link.Parent, gui.Parent = game:GetService('ReplicatedStorage'), sheet, frame, game.Players.LocalPlayer.PlayerGui
task.wait() local taken = false first.AncestryChanged:Once(function() taken = true link.Parent = nil end)
gui.Parent = nil task.wait() sheet:Destroy() return taken and link.Parent == nil""")["values"]
    check(r == [True], "a handler can take a StyleLink out while what holds it leaves", r)


def experiments(h):
    values = h.experiments.get("applicationSettings", h.experiments)
    if not values: return print("without Roblox's experiment settings, as this computer has none")
    want = {k.split("FFlag", 1)[1][:-9]: str(v).split(";")[0].lower() for k, v in values.items() if "FFlag" in k and k.endswith("_IXPValue")}
    got = h("run", on="client", code=f"local got = {{}} for name in game:GetService('HttpService'):JSONDecode([==[{json.dumps(want)}]==]) do local ok, v = pcall(function() return (game :: any):GetFastFlag(name) end) if ok then got[name] = tostring(v) end end return got")["values"][0]
    check(len(got) > 20 and all(want[k] == v for k, v in got.items()), "a test has Roblox's experiment settings", len(got), {k: v for k, v in got.items() if want[k] != v})


def solo_arguments(h):
    for on in ("server", "client"):
        check(h("run", on=on, code="return game:GetService('StudioTestService'):GetTestArgs() == nil")["values"] == [True], f"Solo has no test arguments on the {on}")
        test_settings(h, on)


def solo_assets(h):
    """Plugins on both sides of Solo ask for an asset, and each gets its own answer, the last question first."""
    for on in ("client", "server"): h("press", id="Pick", on=on)
    for k in ("22", "11"): h("press", id=k)
    r = [h("run", on=on, code="task.wait(.2) return workspace:GetAttribute('Picked')")["values"][0] for on in ("client", "server")]; check(r == [11, 22], "what a test's plugins ask for reaches the one that asked", r)


def server_images(h):
    r = h("run", on="server", code="""local content, done = game:GetService('ContentProvider'), {}
local image, sound = Instance.new('ImageLabel'), Instance.new('Sound')
image.Image, sound.SoundId = 'rbxasset://textures/face.png', 'rbxasset://sounds/action_jump.mp3'
for name, o in {image = image, sound = sound} do
    task.spawn(function() content:PreloadAsync({o}) table.insert(done, name) end)
end
task.wait(1) return done""")["values"]
    check(r == [["sound"]], "a test's server waits for an image for good, as in Studio, but not for a sound", r)


def no_animation(h):
    r = h("run", on="server", code="""local rig, animation = Instance.new('Model'), Instance.new('Animation')
animation.AnimationId = 'rbxasset://no/such.rbxm'
local track = Instance.new('Animator', Instance.new('AnimationController', rig)):LoadAnimation(animation)
track:Play() rig.Parent = workspace rig:Destroy() task.wait() return track.Length""")
    lines = [o["text"] for o in r.get("output", [])]
    check(r["values"] == [0] and any(l.startswith("Invalid animation id") for l in lines), "an animation that is no file, loaded outside the place, is an error in the output", r)


def recovery_copies(root, folder="."):
    paths = root.glob(f"{folder}/*_*.rbxl")
    return {(p, info.st_mtime_ns) for p in paths if p.stem.rpartition("_")[2].isdigit() and (info := p.stat()).st_size}


def recovery_in_run(h, root, folder="."):
    h("save")  # Nothing to copy before Run.
    before = recovery_copies(root, folder)
    h("run", code="""game:GetService("StudioTestService"):GetPropertyChangedSignal("EditModeActive"):Once(function()
    workspace:SetAttribute("DuringRun", true)
end)""")
    h("play", mode="run")
    end = time.monotonic() + 15
    while not recovery_copies(root, folder) - before and time.monotonic() < end: time.sleep(.1)
    check(recovery_copies(root, folder) - before and h("status")["unsaved"], "Studio recovers a plugin edit during Run")
    h("stop")


def held_copy(h, root, folder="."):
    copies = [p for p, _ in recovery_copies(root, folder)]
    held = [p.open("rb") for p in copies]  # As a virus scanner or a backup does.
    h("save"); there = h("run", on="edit", code="return true")["values"]
    for f in held: f.close()
    end = time.monotonic() + 10
    while any(p.exists() for p in copies) and time.monotonic() < end: time.sleep(.1)
    check(held and there == [True] and not any(p.exists() for p in copies), "Save goes on while another program reads the recovery copy, which goes as soon as it can", copies)


def union_uploads(h, file):
    h("save")  # No recovery copy is due then that could begin the upload before the next save.
    for _ in range(3):  # An upload that is quicker than the save says nothing. One that a save waits for is always there.
        user = h("run", on="edit", code="""game:SetPlaceId(1)
local a, b = Instance.new("Part", workspace), Instance.new("Part", workspace) a.Size, b.Size = Vector3.new(4, 4, 4), Vector3.new(2, 6, 2)
local u = a:SubtractAsync({b}) u.Name, u.Parent = "OwnShape", workspace a:Destroy() b:Destroy()
return game:GetService("StudioService"):GetUserId()""")["values"][0]
        linked, end = [], time.monotonic() + 40
        while not linked or user and not linked[-1] and time.monotonic() < end:
            if linked: time.sleep(1); h("run", on="edit", code=f"workspace.OwnShape:SetAttribute('Saves', {len(linked)})")
            h("save")
            shape = next(p for p in ElementTree.parse(file).iterfind(".//Item[@class='UnionOperation']/Properties") if p.findtext("string[@name='Name']") == "OwnShape")
            linked.append(shape.find("Content[@name='Content']/uri") is not None)
        h("run", on="edit", code="workspace.OwnShape:Destroy() game:SetPlaceId(0)")
        if not linked[0]: break
    check(not linked[0] and linked[-1] == (user != 0), "a save has a new union in the file itself and doesn't wait for its upload, a later one has the link", user != 0, linked)


def restore_after_save(h, root, folder="."):
    h("run", code="workspace.Gravity += 10")
    h("save")  # Deletes the copy. Restore exactly what it held.
    before = recovery_copies(root, folder)
    h("run", code="workspace.Gravity -= 10")
    return before


def moving_effects(h, root):
    h("run", on="client", code="""local c = workspace.CurrentCamera
c.CameraType = Enum.CameraType.Scriptable
c.CFrame, c.Focus = CFrame.new(0, 100, 20), CFrame.new(0, 100, 0)
local wall = Instance.new("Part", workspace)
wall.Anchored, wall.Size, wall.Position = true, Vector3.new(80, 40, 1), Vector3.new(0, 100, 0)
local p = Instance.new("Part", workspace)
p.Name, p.Anchored, p.Transparency, p.Position = "Lamp", true, 1, Vector3.new(-10, 100, 5)
local light = Instance.new("PointLight", p)
light.Range, light.Brightness, light.Color = 12, 8, Color3.new(1, 0, 0)
local tip = Instance.new("Attachment", p)
tip.Position = Vector3.new(0, 5, 0)
local sparks = Instance.new("ParticleEmitter", tip)
sparks.LockedToPart, sparks.Speed, sparks.Size = true, NumberRange.new(0), NumberSequence.new(5)
sparks.Color, sparks.Lifetime = ColorSequence.new(Color3.new(0, 0, 1)), NumberRange.new(10)
sparks:Emit(25)
local wick = Instance.new("Attachment", p)
wick.Position = Vector3.new(0, -6, 0)
local fire = Instance.new("Fire", wick)
fire.Color, fire.SecondaryColor, fire.Heat, fire.Size = Color3.new(0, 1, 0), Color3.new(0, 1, 0), 0, 5
task.wait(.45) -- Let the new fire emit before measuring its position.
""")
    def lit(name):
        path = root / (name + ".png")
        h("capture", on="client", path=str(path), width=320, height=180, linger=5)
        return picture(path)
    # Metal lights the wall alike at every level, but a mirror shows more at a high one.
    at = (160, 140) if sys.platform == "darwin" else (95, 90)
    if at[0] == 160: h("run", on="client", code="""local p = Instance.new("Part", workspace)
p.Anchored, p.Size, p.Position, p.Material, p.Reflectance = true, Vector3.new(5, 6, .5), Vector3.new(0, 94, 4), Enum.Material.Glass, 1""")
    # An earlier session can have left a lower one, and Studio goes back to that from Automatic.
    h("run", on="client", code="settings().Rendering.QualityLevel = Enum.QualityLevel.Level21")
    before = lit("left")
    # rbx gfx can lend Play a level for the draw alone, leaving Automatic between frames.
    h("run", on="client", code="""local run, r = game:GetService("RunService"), settings().Rendering
local old = Enum.QualityLevel.Automatic
local low = run.RenderStepped:Connect(function() r.QualityLevel = Enum.QualityLevel.Level02 end)
local back = run.PreAnimation:Connect(function() r.QualityLevel = old end)
workspace.Lamp:GetPropertyChangedSignal("Position"):Once(function()
    low:Disconnect() back:Disconnect() r.QualityLevel = old
end)""")
    dim = lit("dim")
    spot = [image.getpixel(at) for image in (before, dim)]
    check(abs(spot[0][1] - spot[1][1]) > 8, "a still uses the Play quality set at RenderStepped", spot)
    h("run", on="client", code="workspace.Lamp.Position = Vector3.new(10, 100, 5) task.wait(1)")
    after = lit("right")
    def follows(name, top, bottom, test, threshold):
        def sides(image):
            return [share(image.crop((x, top, x + 80, bottom)), test) for x in (56, 184)]
        a, b = sides(before), sides(after)
        check(a[0] > threshold > a[1] and b[1] > threshold > b[0], f"{name} follows a part that goes to sleep between pictures", a, b)
    follows("light", 60, 140, lambda c: c[0] > c[1] + 20, .5)
    follows("particle emitter", 24, 60, lambda c: c[2] > c[0] + 80, .04)
    follows("fire", 118, 163, lambda c: c[1] > c[0] + 45, .04)


def moving_trail(h, root):
    h("run", on="client", code="""local c, p = workspace.CurrentCamera, Instance.new("Part")
c.CameraType, c.CFrame, c.Focus = Enum.CameraType.Scriptable, CFrame.new(0,900,20), CFrame.new(0,900,0)
p.Anchored, p.Transparency, p.Parent = true, 1, workspace
local t = Instance.new("Trail", p)
t.Attachment0, t.Attachment1 = Instance.new("Attachment", p), Instance.new("Attachment", p)
t.Attachment0.Position, t.Attachment1.Position = Vector3.yAxis * 3, -Vector3.yAxis * 3
t.FaceCamera, t.Lifetime, t.Color = true, 15, ColorSequence.new(Color3.new(1, 0, 0))
for i = -10, 10 do p.Position = Vector3.new(i, 900, 0) task.wait() end""")
    path = root / "trail.png"
    h("capture", on="client", path=str(path), width=320, height=180, linger=1)
    lit = share(picture(path).crop((136, 82, 184, 98)), lambda c: c[0] > max(c[1], c[2]) + 50)
    check(lit > .5, "a trail crosses the middle before its first picture", lit)


def quiet(h, root):
    h("run", on="client", timeout=20, code="""local s = Instance.new('Sound', game:GetService('SoundService'))
s.Name, s.SoundId, s.Looped, s.Volume = 'Quiet', 'rbxasset://sounds/action_jump.mp3', true, 3
if not s.IsLoaded then s.Loaded:Wait() end
s:Play()""")
    r = h("capture", on="client", path=str(root / "heard.png"), width=320, height=180, frames=10, fps=10, sound=True, timeout=15)
    # macOS stays awake for a loudspeaker in use, and says for whom.
    claims = subprocess.run(["pmset", "-g", "assertions"], capture_output=True, text=True).stdout.splitlines()
    held = [line.strip() for p in h("status")["processes"] for line in claims if f"PID: {p['pid']}." in line]
    check(not held, "a test uses no loudspeaker", held)
    w = Path(r["sound"]).read_bytes(); at = w.index(b"data") + 8; long = (len(w) - at) / int.from_bytes(w[28:32], "little")
    first, last = ((root / f"heard-{n:05}.png").stat().st_mtime for n in (0, 9))
    check(abs(long - (last - first + .1)) < .1 and max(w[at:]) > 0, "a sound that nobody hears is in the recording, as long as its pictures", long, last - first)
    h("run", on="client", code="game:GetService('SoundService').Quiet:Destroy()")


def indoor(h, root, on="client"):
    h("run", on=on, code="""local c = workspace.CurrentCamera
c.CameraType, c.CFrame = Enum.CameraType.Scriptable, CFrame.new(-2, 501.6, 2.4)
game.Lighting.EnvironmentSpecularScale = 1
for _, axis in {Vector3.xAxis, Vector3.yAxis, Vector3.zAxis} do
    for _, distance in {-24, 32} do
        local wall = Instance.new("Part", workspace)
        wall.Anchored, wall.Size = true, Vector3.one * 68 - axis * 66
        wall.Position = Vector3.new(0, 500, 0) + axis * distance
    end
end
local run = game:GetService("RunService")
if run:IsEdit() then
    local start = c.CFrame
    run.Heartbeat:Connect(function()
        c.CFrame = start + Vector3.xAxis * (.3 * math.sin(os.clock() * 4))
    end)
else
    local p = Instance.new("Part", workspace)
    p.Anchored = true
    run.Heartbeat:Connect(function()
        p.Position = Vector3.new(4 + math.sin(os.clock() * 4), 500, -5)
    end)
end""")
    shot = h("capture", on=on, path=str(root / f"indoor-{on}.png"), timeout=30)
    moving = "camera" if on == "edit" else "part"
    check(shot["loaded"], f"a moving {moving} leaves the room's reflections ready for a picture", shot)


def daylight(h, root):
    """With a Sky and an Atmosphere the engine is never done with the sky of a day that goes by. A picture shows the light set just before it."""
    from PIL import ImageChops, ImageStat
    def look(name):
        t = time.monotonic(); r = h("capture", on="client", path=str(root / f"{name}.png"), width=320, height=180, timeout=30)
        return r, time.monotonic() - t, picture(root / f"{name}.png").crop((10, 60, 148, 170))  # the list of players can come over the right
    h("run", on="client", code="""local l, c = game:GetService("Lighting"), workspace.CurrentCamera
workspace:SetAttribute("Hour", l.ClockTime)
Instance.new("Sky", l).Name, Instance.new("Atmosphere", l).Name = "Day", "Day"
c.CameraType, c.CFrame, l.ClockTime = Enum.CameraType.Scriptable, CFrame.lookAlong(Vector3.yAxis * 3000, Vector3.new(0, 1, -3)), 14""")
    noon = look("noon")[2]
    h("run", on="client", code="""workspace:SetAttribute("Day", true)
task.spawn(function()
    while workspace:GetAttribute("Day") do
        game:GetService("Lighting").ClockTime = 18.2 + math.random() / 50
        task.wait()
    end
end)""")
    r, took, passing = look("passing")
    h("run", on="client", code='workspace:SetAttribute("Day", nil)')
    still = look("still")[2]
    h("run", on="client", code="""local l = game:GetService("Lighting")
l.ClockTime = workspace:GetAttribute("Hour")
for _, x in l:GetChildren() do if x.Name == "Day" then x:Destroy() end end""")
    changed, off = (max(ImageStat.Stat(ImageChops.difference(still, i)).mean) for i in (noon, passing))
    check(r["loaded"] and took < 4 and changed > 10 and off < 2, "a picture while the day goes by is finished and shows its light", r, round(took, 2), changed, off)


def refused_sounds(h, root):
    """A game can ask for sounds that Roblox keeps from it, over and over. Studio counts them among the files of a picture, and so one of them is always on its way."""
    busy = h("run", on="client", timeout=20, code="""local all, busy = Instance.new("Folder", workspace), 0 all.Name = "Noises"
for _, id in {"110079888195358", "139042833215636", "87375121110907", "134044487794145", "111984167697371"} do Instance.new("Sound", all).SoundId = "rbxassetid://" .. id end
local beat = game:GetService("RunService").Heartbeat:Connect(function() for _, s in all:GetChildren() do local id = s.SoundId s.SoundId = "" s.SoundId = id s:Play() end end)
all.Destroying:Once(function() beat:Disconnect() end)
for i = 1, 60 do task.wait() if game:GetService("ContentProvider").RequestQueueSize > 0 then busy += 1 end end return busy""")["values"]
    t = time.monotonic(); r = h("capture", on="client", path=str(root / "noises.png"), width=320, height=180, timeout=30); took = time.monotonic() - t
    h("run", on="client", code="workspace.Noises:Destroy()")
    check(r["loaded"] and took < 4, "a picture doesn't wait for sounds that Roblox doesn't give", r, round(took, 2), busy)


def endless_speed_of_sound(h):
    """`SoundService.DistanceFactor` can make the speed of sound endless. Studio's mixer then read far outside the sound and the engine crashed."""
    r = h("run", on="client", timeout=20, code="""local sounds, part = game:GetService("SoundService"), Instance.new("Part")
part.Anchored, part.Position, part.Parent = true, workspace.CurrentCamera.CFrame.Position, workspace
local sound = Instance.new("Sound", part)
sound.SoundId, sound.Looped = "rbxasset://sounds/action_jump.mp3", true
if not sound.IsLoaded then sound.Loaded:Wait() end
sound:Play()
local before = sounds.DistanceFactor
sounds.DistanceFactor = 1e38
task.wait(.5)
local playing = sound.IsPlaying
sounds.DistanceFactor = before
part:Destroy()
return playing""")
    check(r["values"] == [True], "a sound in the world plays on where the speed of sound has no end", r)


def sweep_along_nothing(h):
    """A sweep without a position went on past the end of its list and the engine crashed."""
    r = h("run", on="server", code="""local part = Instance.new("Part")
local ok, why = pcall(function() return game:GetService("GeometryService"):SweepPartAsync(part, {}) end)
part:Destroy()
return ok, tostring(why)""")
    check(r["values"][0] is False, "a sweep along no positions is an error", r)


def joints_in_a_ring(h):
    """An `IKControl` asks where each part is by the joints that move it, and goes from joint to joint up to its root. Two parts that move each other had no end: the engine crashed, or froze where the root was a third."""
    r = h("run", on="server", timeout=20, code="""local model = Instance.new("Model", workspace)
local a, b, c = Instance.new("Part", model), Instance.new("Part", model), Instance.new("Part", model)
a.Anchored = true
for _, pair in {{a, b}, {b, a}} do
    local joint = Instance.new("AnimationConstraint")
    joint.Attachment0, joint.Attachment1 = Instance.new("Attachment", pair[1]), Instance.new("Attachment", pair[2])
    joint.IsKinematic, joint.Parent = true, pair[1]
end
local figure = Instance.new("Humanoid", model)
for _, root in {a, c} do
    local control = Instance.new("IKControl")
    control.ChainRoot, control.EndEffector, control.Target = root, b, a
    control.Parent = figure
    task.wait(.2)
end
model:Destroy()
return true""")
    check(r["values"] == [True], "an IKControl of parts whose joints form a ring", r)
    # Between this moment of a step and the next Studio looks at the joints it already has.
    r = h("run", on="server", timeout=20, code="""local moment = game:GetService("RunService").PreSimulation
local model = Instance.new("Model", workspace)
local a, b, c = Instance.new("Part", model), Instance.new("Part", model), Instance.new("Part", model)
a.Anchored = true
local joints = {}
for _, pair in {{a, b}, {b, c}} do
    local joint = Instance.new("AnimationConstraint")
    joint.Attachment0, joint.Attachment1 = Instance.new("Attachment", pair[1]), Instance.new("Attachment", pair[2])
    joint.IsKinematic, joint.Parent = true, pair[1]
    table.insert(joints, joint)
end
local control = Instance.new("IKControl")
control.ChainRoot, control.EndEffector, control.Target = a, c, Instance.new("Part", model)
control.Parent = Instance.new("Humanoid", model)
Instance.new("Animator", control.Parent)
for _ = 1, 5 do moment:Wait() end
joints[1].Attachment0 = nil
for _ = 1, 5 do moment:Wait() end
model:Destroy()
return true""")
    check(r["values"] == [True], "a joint under an IKControl loses an attachment", r)


def moved_rigs(h, on):
    """What moves a rig tells of each piece as it goes through them. A script that changed the rig then ended the engine."""
    r = h("run", on=on, timeout=30, code="""local out, mode, moment = {}, Enum.IKCollisionsMode.NoCollisions, game:GetService("RunService")
local ok, err = pcall(workspace.IKMoveTo, workspace, workspace, CFrame.identity, 1, 1, mode)
assert(not ok and err:find("Part must be a Part", 1, true), err)
for _, gone in {function(p) p:Destroy() end, function(p) p.Parent = nil end, function(p) p.Parent:Destroy() end} do for first = 1, 3 do
    local all, model, told = {}, Instance.new("Model", workspace), 0
    for i = 1, 3 do local p = Instance.new("Part") p.Position, p.Parent, all[i] = Vector3.new(i * 1.2, 500, 0), model, p end
    for i = 2, 3 do local w = Instance.new("WeldConstraint") w.Part0, w.Part1, w.Parent = all[i - 1], all[i], all[i] end
    for _, p in all do p:GetPropertyChangedSignal("CFrame"):Connect(function() told += 1 if told == 1 then gone(all[first]) end end) end
    workspace:IKMoveTo(all[1], CFrame.new(0, 501, 0), 1, 1, mode) table.insert(out, told > 0)
    model:Destroy() for _, p in all do p:Destroy() end
end end
-- An IKControl moves nothing in Edit.
for _, class in if moment:IsRunning() then {"Attachment", "Part"} else {} do for _, change in {function(c) c.ChainRoot = nil end, function(c) c.EndEffector = c.ChainRoot end, function(c) c.Parent.Parent:Destroy() end} do
    local model, all = Instance.new("Model"), {}
    local at = Instance.new("Part", model) at.Anchored, at.Position = true, Vector3.new(0, 500, 0)
    for i = 1, 5 do
        local x = Instance.new(class)
        if class == "Part" then x.Anchored, x.CFrame = true, at.CFrame * CFrame.new(0, -1, 0) else x.Position = Vector3.new(0, -1, 0) end
        x.Parent, all[i], at = at, x, x
    end
    local goal, control = Instance.new("Part", model), Instance.new("IKControl") goal.Anchored = true
    control.Type, control.ChainRoot, control.EndEffector, control.Target, control.SmoothTime = Enum.IKControlType.Position, all[1], all[5], goal, 0
    control.Parent = Instance.new("AnimationController", model) Instance.new("Animator", control.Parent) local told = 0
    model.Parent = workspace
    for _, x in all do x:GetPropertyChangedSignal("CFrame"):Connect(function() told += 1 if told == 1 then change(control) end end) end
    for i = 1, 60 do
        goal.Position = Vector3.new(3 * math.sin(i / 5), 496, 1)
        moment.Heartbeat:Wait()
        if told > 0 then break end
    end
    table.insert(out, told > 0) model:Destroy()
end end
return out""")["values"][0]
    check(r == [True] * (15 if on == "server" else 9), f"a script that hears of what moves a rig can change the rig, {on}", r)


def random_unions(h):
    """Unions of unions, as chance has it. One can come apart into fewer pieces than before, and have no normals or no size."""
    r = h("run", timeout=60, code="""local G, made = game:GetService("GeometryService"), 0
for lot = 1, 4 do
    local r, home, all = Random.new(lot), Instance.new("Folder", workspace), {}
    local function off(s) return Vector3.new(r:NextNumber(-s, s), r:NextNumber(-s, s), r:NextNumber(-s, s)) end
    local function size(low, high) return Vector3.new(r:NextNumber(low, high), r:NextNumber(low, high), r:NextNumber(low, high)) end
    for i = 1, 6 do
        local p, at, turn = Instance.new("Part", home), off(4), off(3)
        p.Anchored, p.CFrame, p.Size, p.Shape = true, CFrame.new(at) * CFrame.Angles(turn.X, turn.Y, turn.Z), size(.5, 6), r:NextInteger(0, 2)
        all[i] = p
    end
    for _ = 1, 40 do
        local what, part, others = r:NextInteger(1, 10), all[r:NextInteger(1, #all)], {}
        for i = 1, r:NextInteger(1, 3) do others[i] = all[r:NextInteger(1, #all)] end
        local how, ok, new = ({"UnionAsync", "SubtractAsync", "IntersectAsync"})[r:NextInteger(1, 3)], false, nil
        if what < 6 then ok, new = pcall(G[how], G, part, others, {SplitApart = r:NextInteger(1, 2) == 1})
        elseif what < 8 then ok, new = pcall(function() return {part[how](part, others)} end)
        elseif what == 8 then pcall(function() part:SubstituteGeometry(others[1]) end)
        elseif what == 9 then part.Size = size(.1, 12)
        else part.CFrame = others[1].CFrame * CFrame.new(off(3)) end
        for _, p in if ok then new else {} do p.Parent = home made += 1 table.insert(all, p) end
    end
    home:Destroy()
end
return made""")
    check(r["values"][0] > 50, "unions of unions, as chance has it", r)


def restless_light(h, root):
    """A mesh whose bones move with every frame has the light around it due again after each one. A picture is finished all the same, and shows the light of a lamp set just before it."""
    from PIL import ImageChops, ImageStat
    h("run", on="client", timeout=30, code="""local assets, light, camera = game:GetService("AssetService"), game:GetService("Lighting"), workspace.CurrentCamera
local home = Instance.new("Folder", workspace)
home.Name = "Restless"
local mesh = assets:CreateEditableMesh()
local low = mesh:AddBone({Name = "low", CFrame = CFrame.new(0, -4, 0), Virtual = false})
local high = mesh:AddBone({Name = "high", ParentId = low, CFrame = CFrame.identity, Virtual = false})
local v = {}
for k, at in {Vector3.new(-2, -4, 0), Vector3.new(2, -4, 0), Vector3.new(0, 4, -2), Vector3.new(0, 4, 2)} do
    v[k] = mesh:AddVertex(at)
    mesh:SetVertexBones(v[k], {if k > 2 then high else low})
    mesh:SetVertexBoneWeights(v[k], {1})
end
for _, f in {{1, 2, 3}, {1, 4, 2}, {1, 3, 4}, {2, 4, 3}} do mesh:AddTriangle(v[f[1]], v[f[2]], v[f[3]]) end
local moving, floor, lamp = assets:CreateMeshPartAsync(Content.fromObject(mesh)), Instance.new("Part"), Instance.new("Part")
floor.Size, lamp.Size, lamp.Name, lamp.Transparency = Vector3.new(200, 1, 200), Vector3.one, "Lamp", 1
for part, at in {[moving] = Vector3.new(0, 3006, -10), [floor] = Vector3.new(0, 3000, 0), [lamp] = Vector3.new(-20, 3006, 12)} do part.Anchored, part.Position, part.Parent = true, at, home end
local shine = Instance.new("PointLight", lamp)
shine.Range, shine.Brightness = 20, 8
workspace:SetAttribute("Hour", light.ClockTime)
light.ClockTime, camera.CameraType, camera.CFrame = 0, Enum.CameraType.Scriptable, CFrame.lookAt(Vector3.new(0, 3050, 0), Vector3.new(0, 3000, 0), -Vector3.zAxis)
local root = Instance.new("Bone", moving)
local bone, k = Instance.new("Bone", root), 0
root.Name, root.CFrame, bone.Name, bone.CFrame = "low", CFrame.new(0, -4, 0), "high", CFrame.new(0, 4, 0)
local moves = game:GetService("RunService").PreRender:Connect(function()
    k += 1
    bone.Transform = CFrame.new(math.sin(k / 9), 0, 0)
end)
home:GetAttributeChangedSignal("Still"):Once(function() moves:Disconnect() end)""")
    def look(name):
        t = time.monotonic(); r = h("capture", on="client", path=str(root / f"{name}.png"), width=320, height=180, timeout=30)
        return r, time.monotonic() - t, picture(root / f"{name}.png").crop((130, 130, 250, 168))  # between the chat, Roblox's notes and what an earlier check moves along the edge
    look("lamp-left"); h("run", on="client", code="workspace.Restless.Lamp.Position += Vector3.xAxis * 40")
    r, took, moved = look("lamp-right")
    h("run", on="client", code='workspace.Restless:SetAttribute("Still", true)'); still = look("lamp-still")[2]
    h("run", on="client", code='game:GetService("Lighting").ClockTime = workspace:GetAttribute("Hour") workspace.Restless:Destroy()')
    left, right = (sum(ImageStat.Stat(moved.crop(half)).mean) / 3 for half in ((0, 0, 60, 38), (60, 0, 120, 38)))
    off = max(ImageStat.Stat(ImageChops.difference(moved, still)).mean)
    check(r["loaded"] and took < 4 and right > left + 10 and off < 2, "a picture beside a mesh that never rests is finished and shows its light", r, round(took, 2), round(left), round(right), off)


def scene_counts(h):
    seen =h("run", on="client", timeout=20, code="""local stats = game:GetService("Stats")
local p = Instance.new("Part")
p.Anchored, p.Shape, p.Size = true, Enum.PartType.Ball, Vector3.one * 3
p.CFrame = workspace.CurrentCamera.CFrame * CFrame.new(0, 0, -6)
-- Something larger can leave the view meanwhile, as a character that falls. Then the count starts anew.
local more = false
for _ = 1, 10 do
    local before, start = stats.SceneTriangleCount, os.clock()
    p.Parent = workspace
    repeat task.wait() until stats.SceneTriangleCount > before or os.clock() - start > 1
    more = stats.SceneTriangleCount > before and stats.SceneDrawcallCount > 0
    p.Parent = nil
    if more then break end
end
p:Destroy()
return more""")["values"]
    check(seen == [True], "the game's triangle count changes without a capture", seen)


def moving_mesh(h, root):
    # Studio delivers mesh changes for both sides on the next picture of either one.
    h("run", on="server", code="""local a = game:GetService("AssetService")
local m = a:CreateEditableMesh()
local top = m:AddVertex(Vector3.yAxis)
m:AddTriangle(m:AddVertex(-Vector3.xAxis), m:AddVertex(Vector3.xAxis), top)
local p = a:CreateMeshPartAsync(Content.fromObject(m))
p.Anchored, p.Position, p.Parent = true, Vector3.new(0, 10, 0), workspace
game:GetService("RunService").Heartbeat:Connect(function()
    m:SetPosition(top, Vector3.new(math.sin(os.clock()), 1, 0))
end)""")
    frames = [h("capture", path=str(root / f"mesh-{side}.png"), on=side, width=320, height=180)["frames"]
              for side in ("server", "client")]
    check(frames == [1, 1], "the client can draw while the server changes an EditableMesh", frames)


def game_screenshot(h, root):
    h("run", on="client", code="""local c = workspace.CurrentCamera
c.CameraType, c.CFrame, c.Focus = Enum.CameraType.Scriptable, CFrame.new(0, 40, 0), CFrame.new(0, 40, -50)""")
    film = beside(h, "capture", on="client", path=str(root / "sparse.png"), width=320, height=180, frames=3, fps=1)
    end = time.monotonic() + 10
    while not (root / "sparse-00000.png").exists() and time.monotonic() < end: time.sleep(.05)
    # The second screenshot should show the first one, still on screen over the green wall.
    for i, when in enumerate(("between recorded frames", "after the recording")):
        h("run", on="client", code="""local shot
game:GetService("CaptureService"):CaptureScreenshot(function(id) shot = id end)
repeat task.wait() until shot
workspace.Wall.Color = Color3.new(0, 1, 0)
local gui = game.Players.LocalPlayer.PlayerGui.ScreenGui
local image = gui:FindFirstChild("ImageLabel") or Instance.new("ImageLabel", gui)
image.Size, image.Image = UDim2.fromScale(1, 1), shot
repeat task.wait() until image.IsLoaded""", timeout=10)
        if i == 0: film()
        h("capture", on="client", path=str(root / "shot.png"), width=320, height=180, linger=5)
        wall = share(picture(root / "shot.png"), red)
        check(wall > .25, f"a game's screenshot {when} shows the wall before it changed", wall)


def early_reader(h):
    """Puts the script for early_read into the place."""
    h("run", on="edit", code="""local actor = Instance.new('Actor') actor.Name = 'Early'
Instance.new('Script', actor).Source = [[local gui = game:GetService('GuiService') task.desynchronize()
local on = gui.AutoSelectGuiEnabled task.synchronize() script.Parent:SetAttribute('Read', on)]] actor.Parent = game.ServerScriptService""")


def early_read(h):
    """Ordinary Studio ends itself as such a test starts."""
    r = h("run", on="server", code="return game.ServerScriptService.Early:GetAttribute('Read')")["values"]
    check(r == [True], "a server's first script can read in parallel what makes a service", r)


def not_luau(h):
    """Nothing runs then that could answer. Who sent it waited for all of its time."""
    said = [(side, code, h.refused("run", on=side, code=code, timeout=10)) for side in ("server", "client") for code in ("local a = = 3", "if true then")]
    check(all("xpected" in s for *_, s in said), "a command in a test that isn't Luau is told at once", said)


def solo(h, root):
    folder = f"renium-headless-{h.p.pid}-*/AutoSaves"
    before = recovery_copies(root, folder)
    place = Path(h("status")["place"])
    with place.open("rb"):
        late = h.refused("save", timeout=.1)
        early = h.refused("play", mode="solo", timeout=.1)
        check("timed out" in late and "timed out" in early and h("status")["play"] == "Stopped", "Play waits for a save still writing after timeout", late, early)
        h("run", code='workspace:SetAttribute("DuringSave", true)')
    h("play", mode="run")
    # If Studio took its snapshot after the edit, the place itself already holds it.
    attrs = ElementTree.parse(place).findtext(".//Item[@class='Workspace']/Properties/BinaryString[@name='AttributesSerialize']", "")
    check(recovery_copies(root, folder) - before or b"DuringSave" in base64.b64decode(attrs), "Save or recovery keeps the edit made during Save")
    h("stop")
    union_uploads(h, place)
    recovery_in_run(h, root, folder)
    h("save")  # Change only an attribute after the writer has finished.
    before = recovery_copies(root, folder)
    h("run", code='workspace:SetAttribute("BeforeSolo", true)')
    h("play", mode="run")
    check(recovery_copies(root, folder) - before, "Studio recovers an attribute alone before Run")
    h("stop")
    early_reader(h)
    before = restore_after_save(h, root, folder)
    prior = h("run", code=LEVELS)["values"]
    h("prepare"); h("play", mode="solo", timeout=90); s = h("status"); check(s["play"] == "Running(Solo)", "play starts a test with one player", s); side = "return game:GetService('RunService'):IsServer(), #game:GetService('Players'):GetPlayers()"
    check(recovery_copies(root, folder) - before, "Studio recovers the edit after a save before Solo")
    early_read(h); not_luau(h)
    panel = "Probe panel"
    got = [h("run", on="server", code=side)["values"]]
    h("press", id=panel)  # Open it at the first switch, while Studio still restores the client's docks.
    got += [h("run", code=side, **k)["values"] for k in (dict(on="client"), {})]; check(got == [[True, 1], [False, 1], [False, 1]], "run on the server, the client and without on", got)
    experiments(h); solo_arguments(h); bare_hands(h); left_object(h); out_of_place(h)
    services = h("run", on="client", code="""for _, name in {"ControllerService", "MeshContentProvider", "SolidModelContentProvider",
    "HSRDataContentProvider", "TextBoxService", "VideoScreenCaptureService", "EncodingService"} do
    if not game:FindFirstChild(name) then return name end
end return true""")["values"]
    check(services == [True], "Studio services exist before the first client picture", services)
    first_service(h, "DraftsService")
    expired_run(h)
    said = lambda k: h("run", on=k, code="Said = Said or {} game:GetService('LogService').MessageOut:Connect(function(m) table.insert(Said, m) end) print('mine') task.wait(.2) return Said, game:GetService('LogService'):GetLogHistory()")["values"]
    for k in ("server", "client"): r = said(k); check(r[0] == ["mine"] and any(m["message"] == "mine" for m in r[1]) and "renium-headless" not in str(r), "a game hears what a run prints and nothing of ours, on the " + k, r)
    r = h("wait", seconds=.5); check(500 <= r["ms"] < 5000, "wait for half a second", r); h("wait", until="workspace.DistributedGameTime > 1 -- a remark", on="server", timeout=30)
    inputs(h); controllers(h); phone_input(h); style_rules(h); cut_texts(h); turned_drag(h); modal_buttons(h); moved_text(h); board_text(h); surface_layout(h); server_hits(h); hidden_selection(h); server_images(h); no_animation(h)
    h("look", on="server", panel=panel); h("input", panel=panel, events=[{"mouse": "left", "at": "Take"}])
    check(h("run", on="server", code="return workspace:GetAttribute('Clicks')")["values"] == [1], "look switches to the server's panel and input stays there")
    panel_image(h, "server")
    server = root / "server-panel.png"
    h("capture", on="server", panel=panel, path=str(server), timeout=30)
    image = picture(server)
    check(image.width > 600 and share(image, green) > .8, "the Solo server draws the wide green panel its plugin asked for", image.size)
    solo_assets(h); h("run", on="client", code=side)
    tested(h, root, "client"); prints(h, "client"); r = h("capture", path=str(root / "film.png"), width=320, height=180, frames=12, fps=10, sound=True, on="client", timeout=30); film = sorted(root.glob("film-*.png")); at = [[x for x in range(320) if green(i.getpixel((x, 175)))] for i in map(picture, film)]
    check(r["frames"] == len(film) == 12 and sum(a != b for a, b in zip(at, at[1:])) >= 9, "a recording has all its pictures, and the bar moves in them", r, at)
    w = Path(r["sound"]).read_bytes(); at = w.index(b"data") + 8; long, loud = (len(w) - at) / int.from_bytes(w[28:32], "little"), max(w[at:])
    duration = film[-1].stat().st_mtime - film[0].stat().st_mtime + .1  # The last picture stays for one interval.
    check(long > .8 and abs(long - duration) < .1 and loud > 0, "its sound is as long and is not silent", long, duration, loud)
    out_of_view(h, root)
    (root / "blocked-00001.png").mkdir()
    previous = root / "blocked.wav"
    previous.write_bytes(w)
    error = h.refused("capture", path=str(root / "blocked.png"), width=160, height=90, frames=2, fps=10, sound=True, on="client")
    check("blocked-00001.png" in error and previous.read_bytes() == w, "a failed last frame leaves the previous soundtrack intact", error)
    moving_effects(h, root); screen_after_picture(h, root, "client")
    # A screenshot covers the whole view from then on.
    daylight(h, root); refused_sounds(h, root); restless_light(h, root); endless_speed_of_sound(h); sweep_along_nothing(h); joints_in_a_ring(h); moved_rigs(h, "server")
    game_screenshot(h, root)
    moving_mesh(h, root)
    scene_counts(h)
    indoor(h, root)
    h("run", on="client", code="settings().Rendering.QualityLevel = Enum.QualityLevel.Level05")
    for what, k in ("capture", dict(path=str(root / "long.png"), frames=10000, fps=10, width=160, height=90, linger=2)), ("draw", dict(seconds=60)): n = h.ask(what, on="client", **k); time.sleep(1.5); at = time.monotonic(); h("finish", on="client", of=what); r = h.answer(n)["result"]; check(0 < r["frames"] < 1000 and time.monotonic() - at < 15, f"finish ends a {what}", r)
    h("press", id="Pick", on="client")
    h("run", on="server", code="workspace.Floor:Destroy() " + EDIT_SCRIPT); stopped = cut(h, root, "client")
    restored = h("run", code=LEVELS)["values"]
    check(restored == prior, "the first command after Stop sees the original graphics levels", prior, restored)
    s = h("status"); check(s["play"] == "Stopped" and h("run", code="return workspace:FindFirstChild('Floor') ~= nil")["values"] == [True], "stop gives the place back as it was", s)
    r = h("plugins"); check("question" not in r, "what a plugin still asked for goes with its test", r)
    check(any("keepScripts" in o["text"] for o in stopped["output"]) and h("run", code=EDITED)["values"] == [False], "stop warns when it discards a script edit", stopped)
    cut_early(h, root)


def out_of_view(h, root):
    """Code for one side of Solo while the other is filmed."""
    for shown, other in (("client", "server"), ("server", "client")):
        mine, h.link = h.link, h.connect()
        k = h.ask("capture", path=str(root / f"beside-{shown}.png"), width=160, height=90, frames=600, fps=10, on=shown)
        h.link, films = mine, h.link
        end = time.monotonic() + 30
        while not (root / f"beside-{shown}-00002.png").exists() and time.monotonic() < end: time.sleep(.1)
        got = [h("run", on=on, code="task.wait() return game:GetService('RunService'):IsServer(), workspace.Floor.Parent == workspace")["values"] for on in (other, shown, other)]
        second = dict(path=str(root / "beside.png"), on=other)
        # Only the Mac films both sides at once.
        right = h("capture", **second)["frames"] == 1 if sys.platform == "darwin" else "one side at a time" in h.refused("capture", **second)
        h("finish", on=shown); h.link = films; r = h.answer(k); h.link = mine; films.close()
        check(got == [[on == "server", True] for on in (other, shown, other)] and right and r["result"]["frames"] > 2, f"run reaches the {other} while the {shown} is filmed", got, right, r)


LEVELS = "return settings().Rendering.EditQualityLevel.Value, settings().Rendering.QualityLevel.Value, UserSettings().GameSettings.SavedQualityLevel.Value"


def cut_early(h, root):
    """Solo's server has a view of its own, which goes with the test."""
    def choose(n):
        return h("run", code=f"settings().Rendering.QualityLevel = Enum.QualityLevel.Level{n:02} task.wait(1.25) " + LEVELS)["values"]
    # A new level set immediately after Stop must survive the old slider's update.
    before = choose(9)
    h("play", mode="solo")
    inherited = h("run", on="client", code="task.wait(.75) " + LEVELS)["values"]
    check(inherited[1:] == before[1:] == [9, 4], "Solo inherits Edit's manual graphics level and slider", before, inherited)
    during = h("run", on="client", code="settings().Rendering.QualityLevel = Enum.QualityLevel.Level21 task.wait(.75) " + LEVELS)["values"]
    mine, h.link = h.link, h.connect()
    k = h.ask("capture", path=str(root / "early.png"), width=160, height=90, frames=900, fps=10, on="server"); h.link, films = mine, h.link
    time.sleep(.2); h("stop", timeout=60); at = time.monotonic()
    h.link = films; r = h.answer(k); h.link = mine; films.close()
    check(time.monotonic() - at < 15 and ("over before its first picture" in str(r.get("error")) or 0 < r["result"]["frames"] < 50), "a recording of the Solo server ends with a test that is stopped at once", r)
    now = h("run", code=LEVELS)["values"]
    later = h("run", code="task.wait(.75) " + LEVELS)["values"]
    check(before[1] == 9 and during[1] == 21 and now == later == before, "Stop restores the manual level and slider without rounding", before, during, now, later)
    # On Wine, writing ahead of a running renderer used to turn 9 into 8.
    top, again = choose(21), choose(9)
    check(top[1:] == [21, 10] and again[1:] == [9, 4], "Edit keeps the exact level selected from maximum quality", top, again)
    h("run", code="""settings().Rendering.QualityLevel = Enum.QualityLevel.Level05
task.spawn(function() game:GetService("StudioTestService"):ExecutePlayModeAsync(0) end)""")
    # The slider can round 5 to 4 for just one frame while the client starts.
    inherited = h("run", on="client", code="""local finish = os.clock() + .75
repeat task.wait() until settings().Rendering.QualityLevel.Value ~= 5 or os.clock() >= finish
""" + LEVELS, timeout=30)["values"]
    h("stop")
    after = h("run", code=LEVELS)["values"]
    check(inherited[1:] == after[1:] == [5, 2], "a script starts Solo immediately at its chosen graphics level and keeps it after Stop", inherited, after)
    if sys.platform != "darwin":
        # Reproduce Studio's late copy of the previous slider between Edit and the Solo client.
        choose(15)
        before = h("run", code="""local r = settings().Rendering
r.QualityLevel = Enum.QualityLevel.Level08
game:GetService("StudioTestService"):GetPropertyChangedSignal("EditModeActive"):Once(function()
    task.defer(function() r.QualityLevel = Enum.QualityLevel.Level14 end)
end)
""" + LEVELS)["values"]
        h("play", mode="solo")
        server, client = [h("run", on=k, code=LEVELS)["values"] for k in ("server", "client")]
        h("stop")
        after = h("run", code=LEVELS)["values"]
        check(before[1:] == [8, 7] and server[1:] == client[1:] == after[1:] == [8, 4], "a late copy of Edit's old slider cannot choose Solo's level", before, server, client, after)

        # A plugin can return a level borrowed for a picture via another slider step.
        h("run", code="""local r, u = settings().Rendering, UserSettings().GameSettings
local test = game:GetService("StudioTestService")
repeat task.wait() until test.EditModeActive
local watch
watch = test:GetPropertyChangedSignal("EditModeActive"):Connect(function()
    if not test.EditModeActive then return end
    watch:Disconnect()
    repeat r.QualityLevel = Enum.QualityLevel.Level15 task.wait() until u.SavedQualityLevel.Value == 7
    r.QualityLevel = Enum.QualityLevel.Level08
    local untilTime = os.clock() + 1
    repeat task.wait() until r.QualityLevel.Value ~= 8 or os.clock() >= untilTime
    workspace:SetAttribute("ReturnedLevel", r.QualityLevel.Value)
end)""")
        h("play", mode="solo")
        h("run", on="client", code="settings().Rendering.QualityLevel = Enum.QualityLevel.Level21 task.wait(.75)")
        h("stop")
        h("wait", until="workspace:GetAttribute('ReturnedLevel') ~= nil", timeout=8)
        after = h("run", code="return workspace:GetAttribute('ReturnedLevel'), UserSettings().GameSettings.SavedQualityLevel.Value")["values"]
        check(after == [8, 4], "Studio keeps the level a plugin returns while Stop restores the slider", after)


def automatic_again(bundle):
    """Studio saves the level that cut_early sets by hand, and on the Mac all runs share one home: their tests would be drawn at it.
    After a test Edit takes the level of its slider again whenever a script chooses Automatic, and no script can set the slider."""
    for path in Path(bundle, "home/Library/Roblox").glob("Global*Settings_*.xml"):
        text = path.read_text("utf8"); clean = re.sub(r'(name="(Edit|Saved)?QualityLevel">)\d+', r"\g<1>0", text)
        if clean != text: new = path.with_suffix(".renium"); new.write_text(clean, "utf8"); new.replace(path)


def cut(h, root, on):
    mine, h.link = h.link, h.connect(); k = h.ask("capture", path=str(root / f"{on}.png"), width=320, height=180, frames=900, fps=10, sound=True, on=on); h.link, other = mine, h.link
    # Allow for the default content wait before the first frame, even on a slow connection.
    end = time.monotonic() + 10
    while not (root / f"{on}-00029.png").exists() and time.monotonic() < end: time.sleep(.1)
    stopped = h("stop", timeout=60); h.link = other; r = h.answer(k); h.link = mine
    frames = sorted(root.glob(f"{on}-*.png")); film = len(frames); v = r.get("result", {})
    audio = Path(v["sound"]).stat().st_size > 9999 if v.get("sound") else sys.platform == "darwin"
    check(v.get("frames") == film and 5 < film < 200 and audio and not list(root.glob(f"{on}*.part")), f"a recording of {on} whose test ends is what it has by then", r, film)
    if sys.platform == "darwin" and v.get("sound") and film > 1:
        first, last = frames[0].stat().st_mtime, frames[-1].stat().st_mtime
        sound = Path(v["sound"]).stat().st_mtime
        check(abs(sound - first) < abs(sound - last), "the WAV is dated at the start of the recording", first, last, sound)
    return stopped


def start_run(h):
    h("prepare", mode="run"); h("play", mode="run")
    r = h("run", code="return game:GetService('RunService'):IsRunning(), #game:GetService('Players'):GetPlayers()", on="server")["values"]
    check(r == [True, 0], "Run starts the simulation with no players", r)


def closing_error(h, stopped, mode, player=None):
    closed = stopped.get("output", []) + h("wait", seconds=.5).get("output", [])
    last = [o["from"] for o in closed if o["text"] == "closed Workspace"]
    if player: check(last == [player], f"{mode} tells what {player} prints last, when its plugins have left", closed)
    failed = [(o["level"], o["from"]) for o in closed if o["text"].endswith(": closing failed")]
    check(failed == [("error", "server")], f"{mode} tells of an error in BindToClose", closed)


def slow_stop(h):
    """On a computer with too much to do, Studio's question about script changes can wait for its answer."""
    import ctypes
    nt, kernel = ctypes.WinDLL("ntdll"), ctypes.WinDLL("kernel32"); kernel.OpenProcess.restype = ctypes.c_void_p
    program = ctypes.c_void_p(kernel.OpenProcess(0x800, 0, h.p.pid)); stopped = h.ask("stop", keepScripts=True); time.sleep(.003)
    nt.NtSuspendProcess(program); time.sleep(1.2); nt.NtResumeProcess(program); kernel.CloseHandle(program)
    r = h.answer(stopped); closing_error(h, r.get("result", {}), "Run")
    check("result" in r and h("run", code=EDITED)["values"] == [True], "stop gets through although nobody answers Studio's question for a second", r)


def early_ends(h):
    """Tests that a script of the game ends in its first moment."""
    # All 17 tests share one reply. Give just this connection time to receive it.
    timeout = 300
    own, h.link = h.link, h.connect(timeout + 10)
    try:
        got, took = h("run", code="""local S, got, took = game:GetService('StudioTestService'), {}, {}
for i = 1, 17 do
    local at = os.clock()
    got[i] = i > 5 and S:ExecuteRunModeAsync(6) or S:ExecutePlayModeAsync(i > 4 and 8 or 6)
    took[i] = os.clock() - at
end
return got, took""", timeout=timeout)["values"]
    finally: h.link.close(); h.link = own
    print("seconds per scripted test (5 Solo, 12 Run)", [round(s, 2) for s in took], flush=True)
    check(got == [7] * 17 and max(took) < 40, "a script starts one test right behind the other, and gets what each of them ends with", got, took)
    r = h("run", code="""local S, s = game:GetService('StudioTestService'), Instance.new('Script', game.ServerScriptService)
s.Source = "local t = game:GetService('StudioTestService') print('begun') t:EndTest(t:GetTestArgs()) print('over')"
local ran, refused = 0, 0
for _ = 1, 3 do
    local left = 8
    for i = 1, left do task.spawn(function()
        local ok, r = pcall(S.ExecuteRunModeAsync, S, -i)
        if ok and r == -i then ran += 1 elseif not ok and tostring(r):find('in progress') then refused += 1 end
        left -= 1
    end) end
    while left > 0 do task.wait() end
end
s:Destroy() return ran, refused""", timeout=60)
    check(r["values"] == [3, 21], "every simultaneous test request gets its result or Studio's refusal", r)
    said = [o["text"] for o in r.get("output", [])]; check([said.count(t) for t in ("begun", "over")] == [3, 3], "what such a test prints comes once", r)
    r = h("run", code="""local S = game:GetService('StudioTestService')
local a, b = S:ExecuteMultiplayerTestAsync(1, 6), S:ExecuteMultiplayerTestAsync(1, 6)
workspace:SetAttribute('Once', true)
return a, b""", timeout=90)
    check(r["values"] == [7, 7], "ending one server test leaves the next one alone", r)
    for k in (dict(mode="solo"), dict(mode="server", clients=1)):
        if h("play", timeout=60, **k).get("ended"):
            r = h("run", code="return game:GetService('RunService'):IsEdit()")["values"]; check(r == [True], f"a command right behind a play that has ended goes to Edit, {k}", r)
        time.sleep(3); s = h("status"); check(s["play"] == "Stopped", f"a play whose script ends it at once is over, {k}", s)
    h("run", code="workspace:SetAttribute('Once', nil)"); time.sleep(1)


def stuck_play(h):
    """Listeners that never return run out of time again and again, also when what asks about them has closed."""
    h("play", mode="solo", timeout=60)
    h("run", on="client", code="game.Close:Connect(function() while true do end end) task.delay(.3, function() for _ = 1, 4 do game:GetService('RunService').Heartbeat:Connect(function() while true do end end) end end)")
    time.sleep(.8); at = time.monotonic(); said = h("stop", timeout=60).get("output", []) + h("play", mode="run", timeout=60).get("output", []); took = time.monotonic() - at; h("stop", timeout=60)
    check(h("run", on="edit", code="return 42")["values"] == [42], "the next test and Edit work behind stuck listeners of the last test")
    # With Studio's 10 s for each it is over 40 s. A busy disk alone can make this start take 15.
    check(took < 30, "the next test does not wait for each of them", took)
    timeouts = [o["text"] for o in said if "Script timeout" in o["text"]]
    check(not timeouts, "a script that a Stop cuts short is not said to have run out of time", timeouts[:3])


def stopped_loading(h, root):
    """A test is stopped while its materials load. No picture waits for them, and the next test has them."""
    scene = """workspace.CurrentCamera.CFrame = CFrame.new(0, 500, 0) local there = {{15170041552, 15170042852}, {15491389234, 15491395037}, {15176611827, 15176614083}, {10213456179, 10213427883}}
local mesh = game:GetService('AssetService'):CreateMeshPartAsync(Content.fromUri('rbxasset://fonts/torso.mesh')) mesh.Size = Vector3.new(3.6, 3.6, 1)
for k = 0, 59 do
    local ids = k >= 48 and there[k % 4 + 1]
    local p, d = if ids then mesh:Clone() else Instance.new('Part'), Instance.new(if ids then 'SurfaceAppearance' else 'Decal')
    p.Anchored, p.CFrame = true, workspace.CurrentCamera.CFrame * CFrame.new(k % 12 * 4 - 22, k // 12 * 4 - 8, -40)
    d.ColorMap, d.NormalMap = `rbxassetid://{ids and ids[1] or k * 1000}`, `rbxassetid://{ids and ids[2] or k * 1000 + 1}`
    d.Parent, p.Parent = p, workspace
end"""
    images = [15170041552, 146872602, 119364093, 6905013112, 15170042852, 15491389234, 6905723686, 79414220598364, 6372755229, 15491395037,
              15176611827, 35750049, 144080495, 12685791118, 15176614083, 10213456179, 321741599, 286951068, 7699086, 10213427883]
    def labels(some): h("run", on="server", code=f"local first, images = {some.start}, {{{','.join(str(images[k]) for k in some)}}}" + """
local labels = Instance.new('Folder', workspace)
labels.Name = 'Labels'
for k, image in images do
    local p, g, at = Instance.new('Part'), Instance.new('BillboardGui'), first + k - 1
    p.Anchored, p.Transparency, p.CFrame = true, 1, workspace.CurrentCamera.CFrame * CFrame.new(at % 10 * 9.6 - 43.2, at < 10 and 18 or -18, -40)
    g.Size, g.Parent = UDim2.fromScale(8, 8), p
    local i = Instance.new('ImageLabel', g)
    i.Size, i.BackgroundTransparency, i.Image, p.Parent = UDim2.fromScale(1, 1), 1, `rbxassetid://{image}`, labels
end""")
    for n, wait in enumerate((.05, .15, .3, .05)):
        h("play", mode="run")
        h("run", on="server", code=scene); labels(range(n * 5, n * 5 + 5))
        mine, h.link = h.link, h.connect()
        k = h.ask("capture", path=str(root / "loading.png"), width=160, height=90, frames=30, fps=30, on="server"); h.link, films = mine, h.link
        time.sleep(wait); h("run", on="server", code="workspace.Labels:Destroy() task.wait()"); h("stop", timeout=60); h.link = films; h.answer(k); h.link = mine; films.close()
    r = h("capture", path=str(root / "loaded.png"), width=160, height=90, on="edit", timeout=20)
    check(r["loaded"], "a picture does not wait for ever for the materials of a test that is over", r)
    from PIL import ImageChops
    h("play", mode="run"); h("run", on="server", code=scene); labels(range(20)); shots = []
    for name, gone in ("materials", "SurfaceAppearance"), ("labels", "ImageLabel"), ("bare", None):
        r = h("capture", path=str(root / f"{name}.png"), width=320, height=180, on="server", timeout=20); shots.append(picture(root / f"{name}.png"))
        if gone: h("run", on="server", code=f"for _, d in workspace:GetDescendants() do if d:IsA('{gone}') then d:Destroy() end end")
    differ = lambda a, b: share(ImageChops.difference(a, b), lambda c: max(c) > 12)
    shown = differ(*shots[:2])
    check(shown > .01, "the next test has the materials that an earlier one was stopped with", shown, r)
    cells = [(int(21 + k % 10 * 30.8) - 13, y, int(21 + k % 10 * 30.8) + 13, y + 26) for k in range(20) for y in (19 if k < 10 else 135,)]
    shown = [round(differ(*(s.crop(c) for s in shots[1:])), 2) for c in cells]
    check(min(shown) > .02, "the next test has the images of the labels that an earlier one was stopped with", shown); h("stop")


def open_scripts(h):
    """A script that a plugin opens covers the player's view, and it can do so while the test closes."""
    opens = "local s = Instance.new('ModuleScript', game.ReplicatedStorage) P:OpenScript(s)"; ours = "local P = plugin or PluginManager():CreatePlugin() "
    frames = "local r = game:GetService('RunService').RenderStepped for _ = 1, 10 do r:Wait() end return true"
    for k in (dict(mode="solo"), dict(mode="server", clients=1)):
        h("play", timeout=60, **k); h("run", on="client", code=ours + opens + " task.wait(.5)")
        check(h("run", on="client", code=frames, timeout=10)["values"] == [True], f"a player has frames behind an open script, {k}")
        h("run", on="server", code=ours + f"game.Close:Connect(function() for _ = 1, 5 do {opens} end end) game:BindToClose(function() task.wait(.4) print('closed in order') end)")
        at = time.monotonic(); said = [o["text"] for o in h("stop", timeout=60).get("output", [])]; took = time.monotonic() - at
        while "closed in order" not in said and time.monotonic() - at < 10: said += [o["text"] for o in h("wait", seconds=.2).get("output", [])]
        check("closed in order" in said and took < 20, f"a server that opens scripts as it closes still does the rest, {k}", took, said)


CHARACTER_SEEN = "(function() local c = game.Players.LocalPlayer.Character local m = c and c:FindFirstChild('Humanoid') return m and workspace.CurrentCamera.CameraSubject == m end)()"


def unseen_screenshot(h):
    """A game takes a screenshot of the sky before anything else is drawn, and keeps it hidden."""
    r = h("run", on="client", code="""local shot
local camera = workspace.CurrentCamera
camera.CameraType, camera.CFrame = Enum.CameraType.Scriptable, CFrame.lookAt(Vector3.new(0, 90, 0), Vector3.new(0, 90, 100))
game:GetService("CaptureService"):CaptureScreenshot(function(id) shot = id end)
local screen = Instance.new("ScreenGui", game.Players.LocalPlayer.PlayerGui)
local image = Instance.new("ImageLabel", screen)
image.Position, image.Image = UDim2.fromOffset(150, 100), "rbxasset://textures/ArrowCursor.png"
local start = os.clock()
repeat task.wait() until (image.IsLoaded and shot) or os.clock() - start > 15
camera.CameraType = Enum.CameraType.Custom
local whole = Instance.new("ImageLabel", Instance.new("ScreenGui", screen.Parent))
whole.Parent.IgnoreGuiInset, whole.Parent.Name, whole.Visible, whole.Size, whole.Image = true, "Shot", false, UDim2.fromScale(1, 1), shot or ""
return image.IsLoaded, type(shot) == "string" and #shot > 0""", timeout=20)
    check(r["values"] == [True, True], "client image and screenshot without a host capture", r)


def show_screenshot(h, root):
    h("run", on="client", code="game.Players.LocalPlayer.PlayerGui.Shot.ImageLabel.Visible = true")
    h("capture", on="client", path=str(root / "first shot.png"), width=320, height=180)
    h("run", on="client", code="game.Players.LocalPlayer.PlayerGui.Shot:Destroy()")
    sky = share(picture(root / "first shot.png"), lambda c: c[2] > 150 and c[2] > c[0] + 20)
    check(sky > .25, "a screenshot that a game takes while nothing is drawn has its sky", sky)


def standing(h):
    """Where a test stands still is told, nothing waits for it, and after a Stop its server still does the rest."""
    takes = sys.platform != "darwin"  # Studio's command bar on the Mac waits for the test, too
    debug = "local D, s = game:GetService('ScriptDebuggerService'), game.ServerScriptService "
    # Roblox's old chat asks for something that is not there at first, and catches the error. One of that name takes its place.
    h("run", code="for _, name in {'ChatScript', 'BubbleChat'} do Instance.new('LocalScript', game.StarterPlayer.StarterPlayerScripts).Name = name end")
    h("run", code=debug + """local o = Instance.new('Script', s) o.Name = 'Stands' o.Source = "game:BindToClose(function() task.wait(.3) print('closed in order') end)\\ntask.wait(1)\\nprint('here')\\nwhile true do task.wait(.1) task.spawn(function() error('free') end) end" D:AddBreakpoint(o, {Line = 3})""")
    for k, error in ((dict(mode="run"), None), (dict(mode="solo"), None), (dict(mode="server", clients=1), "free")):
        if error: h("run", code=debug + "D:ClearBreakpoints(s.Stands) D:SetExceptionBreakMode(Enum.DebugBreakModeType.Always)")
        said = h.refused("play", timeout=60, **k); at = time.monotonic(); check(not said or "stands still" in said, "play says so when a test stands still before all of it runs", said)
        while not (stands := h("status").get("stands")) and time.monotonic() - at < 10: h("wait", seconds=.1)
        check(stands and stands["script"] == "ServerScriptService.Stands" and stands["line"] == (4 if error else 3) and (stands.get("error"), stands.get("on")) == ((error, "server") if error else (None, None)), f"status says where a test stands still, {k}", stands)
        if error and takes:
            # A command can take longer than the pause check without yielding.
            slow = "local t = os.clock() repeat until os.clock() - t > 1.2 return 42"
            check(h("run", on="server", code=slow, timeout=20)["values"] == [42], "a server that stands still takes a command")
        at = time.monotonic(); said = h.refused("run", on="server", code="task.wait(.1) return 42", timeout=30)
        check("line 4" in said if error else "ServerScriptService.Stands, line 3" in said, f"a command says why it cannot go on, {k}", said); check(time.monotonic() - at < 15, "and soon")
        at = time.monotonic(); said = h("stop", timeout=60).get("output", []); took = time.monotonic() - at
        while not any(o["text"] == "closed in order" for o in said) and time.monotonic() - at < 10: said += h("wait", seconds=.2).get("output", [])
        check("closed in order" in [o["text"] for o in said] and took < 15, f"a server that stood still closes in order, {k}", took, said[-5:])
    h("run", code=debug + """s.Stands:Destroy() D:SetExceptionBreakMode(Enum.DebugBreakModeType.Unhandled) local o = Instance.new('LocalScript', game.StarterPlayer.StarterPlayerScripts) o.Name = 'Stands' o.Source = "for _ = 1, 9 do task.wait() end while true do task.wait(.1) task.spawn(function() error({}) end) end\"""")
    said = h.refused("play", timeout=60, mode="server", clients=1); at = time.monotonic(); check(not said or "stands still" in said, "play says so when a player stands still", said)
    while not (stands := h("status").get("stands")) and time.monotonic() - at < 10: h("wait", seconds=.1)
    check(stands == {"script": "Players.Player1.PlayerScripts.Stands", "line": 1, "error": "(not a string)", "on": "client1"}, "status says where a player stands still", stands)
    if takes: check(h("run", on="client1", code="return 42", timeout=20)["values"] == [42], "a player that stands still takes a command")
    check(h("run", on="server", code="return 42", timeout=20)["values"] == [42], "its server takes one")
    at = time.monotonic(); h("stop", timeout=60); check(time.monotonic() - at < 15, "a player that stands still leaves at once")
    h("run", code=debug + "D:SetExceptionBreakMode(Enum.DebugBreakModeType.Never) for _, name in {'Stands', 'ChatScript', 'BubbleChat'} do game.StarterPlayer.StarterPlayerScripts[name]:Destroy() end")


def others(h, root):
    start = "task.spawn(function() game:GetService('StudioTestService'):ExecutePlayModeAsync(0) end)"
    h("run", code=start)
    check("already running" in h.refused("play", mode="run"), "Run cannot replace a script's Play while it starts")
    h("stop")
    script_server(h)
    long_step(h)
    start_run(h)
    tested(h, root, "server"); prints(h, "server")
    h("run", on="server", code=EDIT_SCRIPT + " game:BindToClose(function() task.wait(.4) error('closing failed') end)")
    stopped = h("stop", keepScripts=True); kept = h("run", code=EDITED)
    check(kept["values"] == [True], "stop can keep a script edit")
    again = h("play", mode="run")
    closed = [o for r in (stopped, kept, again) for o in r.get("output", [])]
    closing_error(h, {"output": closed}, "Run followed immediately by Run")
    h("run", on="server", code=EDIT_SCRIPT + " game:BindToClose(function() error('closing failed') end)"); slow_stop(h)
    h("play", mode="run")
    h("run", on="server", code="task.delay(.65, function() game:GetService('StudioTestService'):EndTest(1) end)")
    check(h.refused("wait", until="game:GetService('RunService'):IsEdit()", timeout=10), "a wait cannot succeed in Edit after the test ends")
    # The server can reject the wait before Studio has reported the return to Edit.
    h.wait_play("Stopped")
    h("play", mode="run")
    h("run", on="server", code="task.delay(.65, function() game:GetService('StudioTestService'):EndTest(1) end)")
    error = h.refused("input", on="server", events=[{"wait": 30}], timeout=12)
    check("ended" in error, "input stops waiting when Run ends in the editor's process", error)
    h("run", code=start)
    h("stop")
    check(h("status")["play"] == "Stopped", "stop immediately after a script asks for play")
    # Ask straight away, before Studio has even reported Starting.
    for on in ("client", "server"):
        h("run", code=start)
        r = h("run", on=on, code="return game:GetService('RunService'):IsClient()", timeout=20)["values"]
        check(r == [on == "client"], f"a script's test answers for its {on} from the start", r); h("stop")
    # A plugin can start a test just as a command for Edit is on its way.
    folder = f"renium-headless-{h.p.pid}-*/AutoSaves"
    before = recovery_copies(root, folder)
    h("run", code="workspace:SetAttribute('BeforePluginRun', true)")
    count, ran = "local n = (workspace:GetAttribute('Ran') or 0) + 1 workspace:SetAttribute('Ran', n) return n", 0
    for wait in (0, .1, .3):
        h("run", code="task.delay(.2, function() game:GetService('StudioTestService'):ExecuteRunModeAsync(0) end)"); time.sleep(wait)
        bad, end = [], time.monotonic() + 15
        while not bad and time.monotonic() < end:
            at = time.monotonic()
            try: ran = h("run", code=count, on="edit", timeout=20)["values"][0]
            except Exception as e:
                bad = [time.monotonic() - at, str(e)]
        check(bad and bad[0] < 5 and "test" in bad[1], "a command for Edit is answered at once if a test starts before it", bad)
        h.wait_play("Running(Run)")
        if not wait: check(recovery_copies(root, folder) - before, "Studio recovers the edit before a plugin starts Run")
        h("stop")
        ran, got = ran + 1, h("run", code=count, on="edit", timeout=20)["values"]
        check(got == [ran], "Edit takes commands again after such a test, and the refused one does not run late", got, ran)
    stopped_loading(h, root)
    early_ends(h)
    stuck_play(h)
    open_scripts(h); standing(h)
    h("play", mode="solo", timeout=60); h("wait", on="client", until=CHARACTER_SEEN, timeout=30)
    unseen_screenshot(h); show_screenshot(h, root); h("stop", timeout=60)
    headset(h, root)


def long_work(h, root):
    """Studio asks about each only after ten seconds. Most of this is waiting."""
    long_plugin(h)
    asked_stop(h)
    long_command(h)
    local_secrets(h)


def replace_player(h):
    first = h("run", on="client1", code="task.delay(.65, function() game:GetService('StudioTestService'):LeaveTest() end) return game.Players.LocalPlayer.Name")["values"]
    check(first == ["Player1"], "client1 runs as Player1", first)
    error = h.refused("input", on="client1", events=[{"wait": 30}], timeout=12)
    check("ended" in error, "input stops waiting when its player leaves", error)
    clients = lambda: [p["name"] for p in h("status")["processes"] if p["name"].startswith("client")]
    h("run", on="server", code="game:GetService('StudioTestService'):AddPlayers(1)")
    end = time.monotonic() + 30
    while "client3" not in clients() and time.monotonic() < end: time.sleep(.1)
    h("wait", on="client3", until="game.Players.LocalPlayer ~= nil", timeout=60)
    h("wait", on="server", until="#game.Players:GetPlayers() == 2", timeout=60)
    check(clients() == ["client2", "client3"], "a new client has its own name after the first left", clients())


def players(h, root):
    folder = f"renium-headless-{h.p.pid}-*/AutoSaves"
    multiplayer(h, root, lambda: recovery_copies(root, folder))
    replace_player(h)
    server = next(p["pid"] for p in h("status")["processes"] if p["name"] == "server")
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenEventW.restype = ctypes.c_void_p
    event = kernel.OpenEventW(0x100000, False, f"ReniumPlayers3Of{server}")
    if event: kernel.CloseHandle(ctypes.c_void_p(event))
    check(not event and ctypes.get_last_error() == 2, "adding a player leaves no numbering event open on the server")
    h("run", on="server", code="""game:BindToClose(function() task.wait(.5) print('closed safely') end)
game:BindToClose(function() error("closing failed") end)
game:GetService('RunService').Heartbeat:Connect(function() while true do end end)""")
    h("run", on="client2", code=PRINT_LAST)
    stopped = cut(h, root, "client2")
    check(any(o["text"] == "closed safely" for o in stopped["output"]), "a server saves behind a stuck Heartbeat listener", [o["text"][:90] for o in stopped["output"]][-5:])
    closing_error(h, stopped, "a server", "client2")
    s = h("status"); check([p["name"] for p in s["processes"]] == ["edit"], "stop ends all of them", s)
    early_leave(h)
    left_place(h)


def script_server(h):
    """Studio writes the place before it starts a script's server. Until then nothing of such a test shows."""
    server = "task.spawn(function() workspace:SetAttribute('Ended', nil) local got = game:GetService('StudioTestService'):ExecuteMultiplayerTestAsync(0, 0) workspace:SetAttribute('Ended', typeof(got)) end)"
    for play in (True, False):
        h("run", code=server)
        if play: check("already running" in h.refused("play", mode="run"), "Run cannot start beside a script's server that Studio is about to start")
        h("stop", timeout=60); time.sleep(.5)
        check([h("status")["play"], *h("run", code="return workspace:GetAttribute('Ended')")["values"]] == ["Stopped", "nil"], f"a stop ends a script's server test from its first moment and gives it no value, {'behind a refused Run' if play else 'at once'}")
    h("run", code=server.replace("ExecuteMultiplayerTestAsync(0, 0)", "ExecutePlayModeAsync(0)")); h("stop", timeout=60)
    h("wait", on="edit", until="workspace:GetAttribute('Ended') == 'nil'", timeout=5)
    h("run", code="workspace:SetAttribute('Ended', nil)")


def last_scripts(h):
    """A game may take a moment to save something for a player who has gone, also in a listener that ran before."""
    h("run", code="""local s = Instance.new('Script', game:GetService('ServerScriptService')) s.Name = 'Last' s.Source = [[
local P = game:GetService('Players')
P.PlayerRemoving:Connect(function() task.wait(.03) print('saved the player') end)
local function watch(c) c.AncestryChanged:Connect(function(_, to) if not to then task.wait(.03) print('saved the character') end end) end
P.PlayerAdded:Connect(function(p) p.CharacterAdded:Connect(watch) if p.Character then watch(p.Character) end end)]]""")
    for _ in range(2):
        h("play", mode="solo", timeout=60)
        h("wait", on="server", until="game.Players:GetPlayers()[1] and game.Players:GetPlayers()[1].Character and game.Players:GetPlayers()[1].Character.Parent == workspace", timeout=30)
        said = [o["text"] for r in (h("stop"), h("wait", seconds=.3)) for o in r.get("output", []) if o["text"].startswith("saved the ")]
        check(sorted(said) == ["saved the character", "saved the player"], "the server still saves for a player who has just gone", said)
    h("run", code="game.ServerScriptService.Last:Destroy()")


def long_step(h):
    """A script can ask a paused test for days of physics at once."""
    h("play", mode="solo", timeout=60)
    h("run", on="server", code="""game:GetService('RunService'):Pause() task.wait(.2)
local p = Instance.new('Part', workspace) p.Position = Vector3.new(0, 600, 0) workspace:StepPhysics(1e10, {p}) task.wait(.2)
workspace.Terrain:FillBall(Vector3.new(0, 580, 0), 14, Enum.Material.Grass) task.delay(.3, workspace.StepPhysics, workspace, 1e6, {p})""")
    time.sleep(1); check("timed out" in h.refused("run", on="server", code="return 1", timeout=1), "a million seconds of physics are under way")
    at = time.monotonic(); h("stop", timeout=60); check(time.monotonic() - at < 15, "a stop leaves out the rest of a long physics step", time.monotonic() - at)


def early_leave(h):
    """A player that a script sends away during the start leaves the test to the others."""
    h("run", code="""local s = Instance.new('LocalScript', game.ReplicatedFirst) s.Name = 'Away'
s.Source = "local cam, step = workspace.CurrentCamera, game:GetService('RunService').RenderStepped local first = cam.ViewportSize.X task.spawn(function() local gui = Instance.new('ScreenGui', game.Players.LocalPlayer:WaitForChild('PlayerGui')) cam:GetPropertyChangedSignal('ViewportSize'):Once(function() workspace:SetAttribute('Laid', gui.AbsoluteSize.X) end) end) while game.Players.LocalPlayer.Name == 'Player1' do game:GetService('StudioTestService'):LeaveTest() task.wait(.1) end step:Wait() local stepped = cam.ViewportSize.X step:Wait() step:Wait() workspace:SetAttribute('Widths', `{first} {stepped} {cam.ViewportSize.X}`)\"""")
    h("run", code="settings().Rendering.EditQualityLevel = Enum.QualityLevel.Level07")
    r = h("play", mode="server", clients=2, timeout=60); end = time.monotonic() + 30
    while len((s := h("status"))["processes"]) > 3 and time.monotonic() < end: time.sleep(.1)
    check(not r.get("ended") and s["play"] == "Running(Server { clients: 2 })" and len(s["processes"]) == 3, "a server test starts although one of its players leaves at once", r, s)
    h("wait", on="client", until="workspace:GetAttribute('Widths')", timeout=10); widths = h("run", on="client", code="return workspace:GetAttribute('Widths'), workspace:GetAttribute('Laid')")["values"]
    check(widths[0] == "1 1 640", "a player's scripts see the size of the screen from behind the first render step on, as in Studio", widths)
    check(widths[1] == 640, "and a ScreenGui has it by the time that the camera tells", widths)
    h("run", on="client", code="game.Close:Connect(function() local t = os.clock() repeat until os.clock() - t > .8 print('closed late') end)")
    late = h("stop").get("output", []) + h("wait", seconds=1).get("output", [])
    check("closed late" in [o["text"] for o in late], "a player that closes slowly still prints its last line", late[-5:])
    kept = h("run", code="local r = settings().Rendering local at = r.EditQualityLevel.Name r.EditQualityLevel = Enum.QualityLevel.Automatic return at")["values"]
    check(kept == ["Level07"], "Stop leaves the graphics level that was chosen for Edit before a server test", kept)
    h("run", code="game.ReplicatedFirst.Away:Destroy()")


def dying_player(h):
    """What a player's process is asked for does not wait for one that is gone."""
    h("play", mode="server", clients=1, timeout=60); pid = next(p["pid"] for p in h("status")["processes"] if p["name"] == "client1")
    os.kill(pid, signal.SIGSTOP); n = h.ask("plugins", on="client1", timeout=30); time.sleep(.5)
    os.kill(pid, signal.SIGKILL); at = time.monotonic(); r = h.answer(n)
    check("ended before" in str(r.get("error")) and time.monotonic() - at < 5, "a request to a player's process is over when that process is", r)
    check(h("run", on="server", code="return 1")["values"] == [1], "its server goes on")
    h("stop")


def own_panels(h):
    """The server and each player run the plugins in processes of their own, with panels and buttons of their own."""
    for on in ("server", "client2"):
        h("press", id="Panel", on=on, timeout=30)
        h("input", panel="Probe panel", on=on, events=[{"mouse": "left", "at": "a word"}, {"text": on}, {"mouse": "left", "at": "Take"}])
        m = h("press", id="Menu", on=on)["menu"]; h("press", id="Second", on=on); check([i["text"] for i in m] == ["Second"], f"a plugin's menu on {on}", m)
    # The first player hears of it from the server, on a busy computer some time later. "typed" is from Edit.
    r = {on: h("run", on=on, code="for _ = 1, 100 do if workspace:GetAttribute('Word') ~= 'typed' then break end task.wait(.05) end return workspace:GetAttribute('Word'), workspace:GetAttribute('Chosen')")["values"] for on in ("server", "client1", "client2")}
    check(r =={"server": ["server", "Second"], "client1": ["server", "Second"], "client2": ["client2", "Second"]}, "the panels of the server and of a player take clicks and text", r)
    p = {on: [w["open"] for w in h("plugins", on=on)["panels"] if w["title"] == "Probe panel"] for on in ("server", "client1", "client2")}; check(p == {"server": [True], "client1": [False], "client2": [True]}, "each process tells its own panels", p)
    # A panel has the focus, but the game holds the mouse. A turn is not preceded by a click.
    h("run", on="client2", code="""local u = game:GetService('UserInputService')
travel = Vector2.zero
grip = game:GetService('RunService').RenderStepped:Connect(function()
    u.MouseBehavior = Enum.MouseBehavior.LockCenter
    travel += u:GetMouseDelta()
end)
task.wait(.2)""")
    h("input", on="client2", events=[{"state": "move", "by": [40, -10]}] * 5 + [{"wait": .2}])
    moved = h("run", on="client2", code="grip:Disconnect() game:GetService('UserInputService').MouseBehavior = Enum.MouseBehavior.Default return travel.X, travel.Y")["values"]
    check(moved == [200, -50], "a game that holds the mouse gets the whole move after a plugin takes focus", moved)


def multiplayer(h, root, copies):
    from PIL import ImageChops, ImageStat
    end = time.monotonic() + 20
    while not (earlier := copies()) and time.monotonic() < end: time.sleep(.1)
    h("run", code="workspace:SetAttribute('Later', os.clock())")
    end = time.monotonic() + 20
    while not copies() - earlier and time.monotonic() < end: time.sleep(.1)
    before = copies()
    check(earlier and before - earlier, "Studio recovers later edits without another Play")
    # The sky of the Baseplate template comes from the web, and grass takes the renderer a while.
    h("run", on="edit", code="workspace.Terrain:FillBlock(CFrame.new(0, 330, 200), Vector3.new(120, 8, 120), Enum.Material.Grass) local s = Instance.new('Sky') for side, id in {Bk = 6444884337, Dn = 6444884785, Ft = 6444884337, Lf = 6444884337, Rt = 6444884337, Up = 6412503613} do s['Skybox' .. side] = 'rbxassetid://' .. id end s.Parent = game.Lighting")
    h("capture", path=str(root / "kept.png"), on="edit", timeout=30, linger=60); kept = private_mb(h)
    started = h("play", mode="server", clients=2, timeout=90)
    ready = """local links = game:GetService('PluginConnectionService'):GetPluginConnectionsOfType(Enum.PluginConnectionTargetType.Edit)
local bars = 0 for _,d in game:GetService('ScriptEditorService'):GetScriptDocuments() do if d:IsCommandBar() then bars += 1 end end
return #links, #links == 1 and links[1].Connected, bars"""
    states = [h("run", on=on, code=ready)["values"] for on in ("server", "client1", "client2")]
    check(states == [[1, True, 1]] * 3, "the server and both clients have a link to Edit and a command bar when Play answers", states)
    # Under Wine most of the renderer's memory is outside private_mb.
    drop = 150 if sys.platform == "darwin" else 32
    end = time.monotonic() + 10
    while (left := private_mb(h)) > kept - drop and time.monotonic() < end: time.sleep(.1)
    check(left <= kept - drop, "the editor's renderer goes when a test with several players starts", kept, left)
    check(copies() - before, "Studio recovers the terrain edit for a separate server")
    check(not any("Failed to load plugin" in o["text"] and "TransformDragger.rbxm" in o["text"] for o in started.get("output", [])), "standalone processes don't try to load the Edit tool")
    s = h("status"); check(sorted(p["name"] for p in s["processes"]) == ["client1", "client2", "edit", "server"], "a server and two clients have processes of their own", s)
    for on in ("server", "client1", "client2"):
        test_settings(h, on)
    h("run", on="server", code="local p = Instance.new('Part', workspace) p.Name, p.Anchored = 'New', true"); [h("wait", until="workspace:FindFirstChild('New')", on=on, timeout=20) for on in ("client1", "client2")]; r = [h("run", code="return game:GetService('Players').LocalPlayer.Name", on=on)["values"][0] for on in ("client1", "client2")]; check(r[0] != r[1], "both clients see what the server makes, each as its own player")
    check(h("run", code="return game.Players.LocalPlayer.Name")["values"] == r[:1], "the first client answers by default")
    r = [h("run", on=on, code="return game:GetService('UserInputService'):GetLastInputType().Name")["values"] for on in ("client1", "client2")]; check(r == [["Focus"]] * 2, "each player's game has the focus when a test starts", r)
    # Each player's renderer starts with its first picture.
    for on in ("client1", "client2"):
        # A character that comes late, as with a slow connection, takes the camera back. It falls from 100 studs at the middle, past
        # which the camera looks.
        # If the player list is open, Studio adds the second name before making room for its row.
        h("wait", until="""(function()
    local c = game.Players.LocalPlayer.Character
    local m = c and c:FindFirstChild('Humanoid')
    local list = game:GetService('CoreGui'):FindFirstChild('PlayerList')
    local rows = list and list:FindFirstChildWhichIsA('ScrollingFrame', true)
    return m and workspace.CurrentCamera.CameraSubject == m and (not rows or rows.AbsoluteSize.Y >= rows.AbsoluteCanvasSize.Y)
end)()""", on=on, timeout=30)
        h("run", on=on, code="local c = workspace.CurrentCamera c.CameraType, c.CFrame = Enum.CameraType.Scriptable, CFrame.lookAt(Vector3.new(40, 90, 0), Vector3.new(40, 200, 100)) game.StarterGui:SetCoreGuiEnabled('Chat', false)")  # it fades out
        r = h("capture", path=str(root / f"first-{on}.png"), on=on, timeout=30); p = picture(root / f"first-{on}.png")
        # Studio's fallback sky is blue too, even if every face failed to download.
        sky = h("run", on=on, code="""local cp = game:GetService('ContentProvider')
for _, side in {'Bk', 'Dn', 'Ft', 'Lf', 'Rt', 'Up'} do
    local status = cp:GetAssetFetchStatus(game.Lighting.Sky['Skybox' .. side])
    if status ~= Enum.AssetFetchStatus.Success then return side, status.Name end
end return true""")["values"]
        check(r["loaded"] and sky == [True] and share(p, green) > .0005 and share(p, lambda c: c[2] > 100) > .6, f"the first picture of {on} has its screen and sky", r, sky, share(p, green), share(p, lambda c: c[2] > 100))
        time.sleep(1); h("capture", path=str(root / f"later-{on}.png"), on=on, timeout=30); d = max(ImageStat.Stat(ImageChops.difference(p, picture(root / f"later-{on}.png"))).mean); check(d < 2, f"the first picture of {on} is as complete as one a second later", d)
    r = h("capture", path=str(root / "beside.png"), on="edit", timeout=30); v = h("run", on="edit", code="return workspace:FindFirstChild('New') == nil, game:GetService('RunService'):IsRunning()")["values"]; check(share(picture(root / "beside.png"), red) > .5 and v == [True, False], "the edited place answers and shows itself beside them", r, v)
    destroyed_copies(h, "server")
    # The server connects after parenting. Only its listener can dismiss the button.
    h("run", on="server", code="""for _, p in game.Players:GetPlayers() do
    local gui = Instance.new("ScreenGui", p.PlayerGui) gui.DisplayOrder = 7
    local b = Instance.new("TextButton", gui) b.Name = "FirstClick" b.Size = UDim2.fromScale(1, 1)
    b.MouseButton1Click:Once(function() gui:Destroy() end)
end""")
    button = "game.Players.LocalPlayer.PlayerGui:FindFirstChild('FirstClick', true)"
    for on in ("client1", "client2"):
        h("wait", on=on, until=button, timeout=5)
        h("input", on=on, events=[{"mouse": "left", "at": [320, 200]}])
        h("wait", on=on, until=f"not {button}", timeout=5)
    own_panels(h)
    r = h("run", on="server", code="local t = Instance.new('Team', game:GetService('Teams')) for _, p in game.Players:GetPlayers() do p.Team = t end task.wait(.5)")
    check(not any("usePlayerCombinedName" in o["text"] for o in r.get("output", [])), "the player list still shows names when players join a team", r)
    prints(h, "client2")


START = "if game:GetService('RunService'):IsEdit() then assert(game.Lighting:IsA('Lighting')) print('Given starts') end\n"
# Studio counts what a script works itself, not what other programs take from it. So does this.
WORK = """
bar:CreateButton('Work', '', '', 'Work').Click:Connect(function()
    local worked, last = 0, os.clock()
    repeat
        local now = os.clock()
        if now - last < 1e-4 then worked += now - last end
        last = now
    until worked > (workspace:GetAttribute('Worked') and 30 or 20)
    workspace:SetAttribute('Worked', (workspace:GetAttribute('Worked') or 0) + 1)
end)
"""
MAC_PLUGIN = """local test = game:GetService('StudioTestService')
if not test.EditModeActive then return end
test:GetAttributeChangedSignal('WebPort'):Connect(function()
    local web = game:GetService('HttpService')
    for i=1,5 do task.spawn(web.GetAsync, web, 'http://localhost:'..test:GetAttribute('WebPort')..'/'..i) end
end)
workspace:GetAttributeChangedSignal('Start'):Connect(function()
    if workspace:GetAttribute('Start') == 'run' then test:ExecuteRunModeAsync(17)
    else test:ExecutePlayModeAsync(19) end
end)
test:GetAttributeChangedSignal('Resting'):Connect(function()
    task.wait(4)
    local frames = 0
    local c = game:GetService('RunService').RenderStepped:Connect(function() frames += 1 end)
    task.wait(1) c:Disconnect() test:SetAttribute('Frames', frames)
end)
local n = 0
while task.wait(.1) do n += 1 test:SetAttribute('Ticks', n) end"""


def own_plugins(root):
    """What the Mac's user has in the Plugins folder."""
    own = root / "user/Plugins"
    (own / "more").mkdir(parents=True)
    (own / "Own.lua").write_text("""local test = game:GetService("StudioTestService")
if game:GetService("RunService"):IsEdit() then
    plugin:SetSetting("RUNS", (plugin:GetSetting("RUNS") or 0) + 1)
    test:SetAttribute("Runs", plugin:GetSetting("RUNS"))
else
    test:SetAttribute("TestRuns", plugin:GetSetting("RUNS"))
end""".replace("RUNS", RUNS))
    (own / "more/Deeper.lua").write_text("game:GetService('StudioTestService'):SetAttribute('Deeper', true)")
    (root / "Linked.lua").write_text("game:GetService('StudioTestService'):SetAttribute('Linked', true)")
    (own / "Linked.lua").symlink_to(root / "Linked.lua")
    (own / ".DS_Store").write_text("")
    (own / "Barred.lua").write_text(""); (own / "Barred.lua").chmod(0)


RUNS = f"Runs{time.time_ns()}"  # what an earlier test kept in this home moves along
OWN = "local t = game:GetService('StudioTestService') return t:GetAttribute('Runs'), t:GetAttribute('Deeper'), t:GetAttribute('Linked')"


def own_again(exe, bundle, root):
    """The next session finds what the user's plugins kept."""
    def kept(n): return {p.name for p in (root / "user/rbx-storage/p36").iterdir() if p.read_bytes()[-8:] == struct.pack("<d", n)}  # a file for each setting
    first = kept(1)
    check(len(first) >= 1, "settings of the user's plugins stay in the user's folder", first)
    h = Program(exe, bundle, root)
    try:
        late = root / "deferred.rbxlx"; late.write_text('<roblox version="4"><Item class="Workspace"><Properties><token name="SignalBehavior2">2</token></Properties></Item></roblox>')
        os.chflags(late, stat.UF_IMMUTABLE)  # as Finder's "Locked"
        h("open", path=str(late), timeout=90)
        own = [p / "Library/Roblox" / name for p in Path(bundle).glob(f"s-{h.p.pid:x}-*") for name in ("GlobalSettings_13.xml", "placeIDEState")]
        check([p.is_symlink() for p in own] == [False, False], "a session has Studio's settings and the breakpoints of its place for itself, so that one that ends cannot change them", own)
        r = h("run", code=OWN)["values"]
        check(r == [2, True, True], "the user's plugins find their settings in the next session", r)
        other = root / "second"
        other.mkdir()
        way = Way(); second = Program(exe, bundle, other, "--no-plugins", env=way.env)
        try:
            opened = second("open", path=str(late), timeout=90)
            second("run", code="workspace.Gravity += 10")
            warned = any("read-only" in o["text"] for o in opened.get("output", []))
            check(warned and second.refused("save") and second("status")["unsaved"], "the second editor opens read-only and keeps its edits")
            copy = other / "copy.v2.rbxl"
            second("save", path=str(copy.with_suffix("")))
            check(copy.is_file() and h.refused("save", path=str(copy)), "Save As reserves the new file for its editor")
            lost_line(second, other, way)
            one_server_away(second, other, way)
        finally:
            second("close")
            second.p.wait(30)
        ids = {p["id"] for p in h("plugins")["plugins"]}
        check(ids == {"user_Own.lua", "user_Deeper.lua", "user_Linked.lua"}, "only the user's plugins are listed", ids)
        r = h("run", code="local e, at = Instance.new('BindableEvent'), false e.Event:Once(function() at = true end) e:Fire() return at")["values"]
        r += [h("run", code=f"return {i}", timeout=5)["values"][0] for i in range(60)]
        check(r == [False, *range(60)], "commands one after another in a place with deferred events", r)
        recordings(h)
        error = h.refused("save"); check("write-protected" in error, "a place that somebody locked in Finder is not saved over", error)
    finally:
        h("close")
        h.p.wait(30)
        os.chflags(late, 0)
    left = [p.name for p in Path(bundle).glob(f"s-{h.p.pid:x}-*")]; check(not left, "nothing stays of the session of a locked place", left)
    check(len(first & kept(2)) == 1, "a later session writes to the same settings", first, kept(2))


def late_save(exe, bundle, root):
    """A save that ran into its time limit while Studio was busy still finishes, at the latest in `close`."""
    place = root / "late.rbxlx"; place.write_text('<roblox version="4"></roblox>')
    h = Program(exe, bundle, root, "--no-plugins")
    def late(edit):
        before = h("status")["changed_at"]
        h("run", code=f"task.delay(.3, function() Instance.new('Folder', game.ServerStorage).Name = '{edit}' local over = os.clock() + 3 while os.clock() < over do end end)")
        time.sleep(.6)
        status = h("status")
        check(status["unsaved"] and status["changed_at"] > before, "status sees an edit outside a command before the next frame", status)
        error = h.refused("save", timeout=.5)
        check("the save may still finish" in error, "a save says that it may still finish after its time", error)
    try:
        h("open", path=str(place), timeout=90)
        late("FirstEdit"); end = time.monotonic() + 20
        while "FirstEdit" not in text_of(place) and time.monotonic() < end: time.sleep(.05)
        check(time.monotonic() < end, "it finishes once Studio has time again")
        late("LastEdit")
    finally:
        h("close"); h.p.wait(30)
    check("LastEdit" in text_of(place), "close finishes a save that ran into its time limit")


def killed_driver(exe, bundle, root):
    """Somebody ends it while a script runs without end. The editor still saves what nobody did, and goes."""
    place = root / "killed.rbxlx"; place.write_text('<roblox version="4"></roblox>')
    h = Program(exe, bundle, root, "--no-plugins"); h("open", path=str(place), timeout=90); folder = f"renium-headless-{h.p.pid}-*/AutoSaves"
    # Studio's own copy goes with the next save. It would remove a later file of that name as well.
    h("run", code="workspace.Gravity += 1"); end = time.monotonic() + 30
    while not recovery_copies(root, folder) and time.monotonic() < end: time.sleep(.1)
    h("save"); check(time.monotonic() < end and not recovery_copies(root, folder), "Studio's recovery copy goes with a save")
    h("run", code="Instance.new('Folder', game.ServerStorage).Name = 'LastEdit'")
    h("status"); first = h; h.ask("run", code="game:GetService('ScriptContext'):SetTimeout(900) while true do end"); time.sleep(.5)
    h.p.kill(); h.p.wait(); h.port.unlink(); note = Path(f"{h.port}.recovered"); end = time.monotonic() + 60
    while (not note.exists() or any(root.glob(folder + "/*.lock"))) and time.monotonic() < end: time.sleep(.1)
    copies = [p for p, _ in recovery_copies(root, folder)]; told = json.loads(note.read_text("utf8")) if note.exists() else None; h = Program(exe, bundle, root, "--no-plugins")
    try:
        for copy in copies: h("open", path=str(copy), timeout=90)
        there = copies and h("run", code="return game.ServerStorage:FindFirstChild('LastEdit') ~= nil")["values"]
        check(there == [True] and not Path(f"{place}.lock").exists(), "the editor of a killed driver saves the last edits and lets go of the place", copies, there)
        check(told == {"place": str(place), "copy": str(copies[0])} if copies else False, "and says where they are, as the driver does", told)
    finally:
        h("close"); h.p.wait(30)
    left = first.leftovers(bundle); check(not left, "the next session removes what a killed one left", left)


def comes_back(exe, bundle, root):
    """A place that closed because nobody used it opens again with what was not saved, also when its driver is killed before anything else changed."""
    place = root / "left.rbxlx"; place.write_text(PLACE % ""); empty = place.read_bytes(); note = root / "port.json.recovered"
    make = "Instance.new('Folder', game.ServerStorage).Name = '{}'"
    h = Program(exe, bundle, root, "--no-plugins", idle=1); h("open", path=str(place), timeout=90); h("run", code=make.format("NotSaved"))
    h.socket.shutdown(socket.SHUT_RDWR); h.p.wait(60)
    for kill in True, False:
        left = json.loads(text_of(note)); note.unlink(); h = Program(exe, bundle, root, "--no-plugins")
        try:
            at = h("open", path=str(place), changes=left["copy"], timeout=90)
            got = h("run", code="return game.Name:match('^left%.') ~= nil, game.ServerStorage:FindFirstChild('NotSaved') ~= nil")["values"]
            check(got == [True, True] and at["place"] == left["place"] and at["unsaved"], "a place opens again with the changes that nobody saved", kill, got, at)
            if kill:
                web, got, _, _ = save_receiver()
                h("play", mode="server", clients=1, timeout=60)
                h("run", on="server", code=f"""
local function save(reason)
    task.wait(.25)
    game:GetService("HttpService"):PostAsync("http://localhost:{web.server_port}/", reason)
end
game.Players.PlayerRemoving:Connect(function() save("left") end)
game:BindToClose(function() save("closed") end)""")
                h.p.kill(); h.p.wait(); h.port.unlink(); end = time.monotonic() + 90
                while not note.exists() and time.monotonic() < end: time.sleep(.1)
                web.shutdown(); web.server_close()
                check(sorted(got) == ["closed", "left"], "the server saves before a killed driver's editor recovers the place", got)
                check(note.exists(), "they are kept when the driver is killed then"); continue
            h("play", mode="solo", timeout=60); h("stop"); check(h("status")["unsaved"] and place.read_bytes() == empty, "they stay unsaved until somebody saves")
            h("save"); at = h("status"); check("NotSaved" in text_of(place) and not at["unsaved"] and at["place"] == left["place"], "a save puts them into the place's own file", at)
            h("run", code=make.format("Later")); h("save"); check("Later" in text_of(place), "the next save goes there too")
        finally:
            if h.p.poll() is None: h("close"); h.p.wait(30)


def beside(h, method, **params):
    """Asks over a connection of its own, as rbx does. Returns what waits for the answer."""
    own, h.link = h.link, h.connect(); n = h.ask(method, **params); link, h.link = h.link, own
    time.sleep(.2)
    def answer():
        h.link = link
        try: r = h.answer(n)
        finally: h.link = own
        return r["result"]
    return answer


def left_requests(h):
    """A program that ends while its request is at work, as when somebody stops it."""
    for method, params in dict(wait=dict(seconds=90), run=dict(on="edit", code="task.wait(90)", timeout=90)).items():
        own, h.link = h.link, h.connect(); h.ask(method, **params); h.link.close(); h.link = own; time.sleep(.5)
        at = time.monotonic(); h("run", on="edit", code="return 1", timeout=80); took = time.monotonic() - at
        check(took < 20, f"nobody waits for the {method} of a program that is gone", took)


def first_processes(h, root):
    """A script starts a server and a client before this editor has seen any Play."""
    h("run", code="task.spawn(function() game:GetService('StudioTestService'):ExecuteMultiplayerTestAsync(1, {}) end)")
    names = lambda: [p["name"] for p in h("status")["processes"]]
    end = time.monotonic() + 60
    while "client1" not in names() and time.monotonic() < end: time.sleep(.1)
    check(sorted(names()) == ["client1", "edit", "server"], "a script's first server and client can be addressed", names())
    size = lambda **k: [h("capture", on="client1", path=str(root / "sized.png"), timeout=30, **k)[n] for n in ("width", "height")]
    draw = beside(h, "draw", on="client1", seconds=60)
    r = size(width=750, height=401)
    h("finish", of="draw", on="client1"); draw()
    check(r == [750, 401], "a picture gets its size beside a draw", r)
    h("wait", on="client1", until="workspace.CurrentCamera.ViewportSize == Vector2.new(640, 360)", timeout=5); check(True, "the player's screen has its own size again after a picture")
    film = beside(h, "capture", on="client1", path=str(root / "shared.png"), width=320, height=180, frames=600, fps=20, timeout=30)
    r = size(width=200, height=120)
    h("finish", of="capture", on="client1"); film = film()
    check(r == [film["width"], film["height"]] == [320, 180], "a picture beside a recording has the recording's size", r, film)
    h("stop")


def saves_in_test(h, place):
    """Save writes the edited place while Run or Solo goes on, without what the test made."""
    kept, copy = Path(h("status")["place"]), place.with_name("during.rbxlx")
    for mode in ("run", "solo"):
        h("run", code=f"local f = Instance.new('Folder') f.Name = 'Before {mode}' f.Parent = game.ServerStorage")
        h("play", mode=mode)
        h("run", on="server", code="local f = Instance.new('Folder') f.Name = 'Within' f.Parent = game.ServerStorage")
        h("save", path=str(copy), timeout=20)
        text, now = copy.read_text(), h("status")
        goes = h("run", on="server", code="return game.ServerStorage:FindFirstChild('Within') ~= nil")["values"]
        check(f"Before {mode}" in text and "Within" not in text and not now["unsaved"] and now["play"].startswith("Running") and goes == [True],
              f"the edited place is saved during {mode}, which goes on", now["unsaved"], now["play"], goes)
        h("stop")
        h("run", code=f"game.ServerStorage['Before {mode}']:Destroy()")
        check(h("status")["unsaved"], f"an edit after {mode} counts")
    h("save", path=str(kept), timeout=20)


def usb_stick(h, root):
    """On exFAT nothing moves a file only to a free name."""
    stick, image = root / "stick", root / "stick.dmg"; stick.mkdir()
    tool = lambda *a: subprocess.run(["hdiutil", *a, "-quiet"], check=True)
    tool("create", "-size", "8m", "-fs", "ExFAT", "-volname", "Renium", image)
    tool("attach", image, "-nobrowse", "-mountpoint", stick)
    try:
        file = stick / "New.rbxl"; h("save", path=str(file), timeout=20)
        check(file.read_bytes().startswith(b"<roblox!") and h("status")["place"] == str(file), "Save As makes a new file on a USB stick")
    finally: tool("detach", stick, "-force")


def mac(h, root):
    """The editor may rest between requests. A plugin still runs and can start tests itself."""
    def command_bar(side):
        r = h("run", on=side, code="""local user = game:GetService("VirtualUser")
user:StartRecording() user:StopRecording()
return game:GetService("RunService"):IsClient(), script == nil, plugin == nil""")
        check(r["values"] == [side != "server", True, True], f"Studio command bar on {side} can record input", r)

    deep_file(h, root); place = root / "place.rbxlx"
    place.write_text(PLACE % ('<Item class="ServerStorage"><Properties><string name="Name">ServerStorage</string></Properties><Item class="UnionOperation"><Properties>'
                              '<string name="Name">Kept</string><Content name="AssetId"><url>rbxassetid://390000001</url></Content></Properties></Item></Item>'))
    studio = before_open(h, place)
    o = h("open", path=str(place), timeout=90)
    check(o["unsaved"] and h("status")["unsaved"], "Studio adds missing services when it opens a partial place file")
    worked_as(h, studio, o); unsaved_place(h, studio)
    home, = Path(h.p.args[2]).glob(f"s-{h.p.pid:x}-*")
    check(Path(o["logs"]) == home / "Library/Logs/Roblox" and Path(o["logs"]).is_dir(), "open names this session's log folder", o.get("logs"))
    autosaves = home / "Library/Application Support/Roblox/RobloxStudio/AutoSaves"
    h("wait", seconds=.1)
    edit_services(h)
    h.first_line()
    command_bar("edit")
    edit = beside(h, "run", code="task.wait(1.6) return 7")
    check(h.refused("stop") and edit()["values"] == [7], "Stop with no test leaves another program's edit alone")
    prints(h, "edit")
    # More than two 4 MiB files can arrive between reads.
    burst = h("run", code='local s = ("ü"):rep(1500) for i = 1, 3000 do print("burst", i, s) end')["output"]
    seen = [o["text"].split()[1] for o in burst if o["text"].startswith("burst ")]
    skipped = sum(int(o["text"].split()[0]) for o in burst if o["from"] == "headless" and o["text"].endswith(" lines are left out here"))
    check(seen[:1] == ["1"] and seen[-1:] == ["3000"] and len(seen) + skipped >= 3000, "a burst counts every line across output files", len(seen), skipped)
    first_service(h, "PluginConnectionService")
    first_fonts(h)
    plugin_settings(h)
    kept_union(h)
    limit = h("run", code='return settings():GetFVariable("Http3ConnectionRaceLostLimit")')["values"]
    check(limit == ["0"], "Mac Studio starts file transfers on HTTP/2", limit)
    def ticks(): return h("run", code="return game:GetService('StudioTestService'):GetAttribute('Ticks') or 0", timeout=5)["values"][0]
    before = ticks()
    h("run", code="""game:GetService('StudioTestService'):SetAttribute('Resting', true) workspace:SetAttribute('BeforeWait', true)
local sim = game:GetService("StudioDeviceSimulatorService")
local desktop = workspace.CurrentCamera.ViewportSize
sim:SetDeviceAsync("iphone_16")
task.delay(2.5, function()
    local phone = workspace.CurrentCamera.ViewportSize
    -- Let the editor rest again between calls, without a driver request to wake it.
    local start = os.clock()
    for i = 1, 3 do
        sim:StopSimulationAsync()
        task.wait(.2)
        sim:SetDeviceAsync("iphone_16")
        task.wait(.2)
    end
    sim:StopSimulationAsync()
    workspace:SetAttribute("SwitchTime", os.clock() - start)
    task.wait(.5)
    workspace:SetAttribute("Switched", phone ~= desktop and workspace.CurrentCamera.ViewportSize == desktop)
    local assets = game:GetService("AssetService")
    local source = Content.fromUri("rbxasset://textures/face.png")
    start = os.clock()
    for i = 1, 4 do
        task.wait(.2)
        assets:CreateEditableImageAsync(source):Destroy()
    end
    workspace:SetAttribute("ReadTime", os.clock() - start)
end)""")
    time.sleep(6)
    check(ticks() - before > 30, "plugin timers keep running in idle Edit")
    r = h("run", code="return game:GetService('StudioTestService'):GetAttribute('Frames') or 0")["values"][0]
    check(r > 2, "RenderStepped goes on in idle Edit while a plugin is there", r)
    h("wait", on="edit", until="workspace:GetAttribute('ReadTime') ~= nil", timeout=5)
    switched, elapsed, read = h("run", code="return workspace:GetAttribute('Switched'), workspace:GetAttribute('SwitchTime'), workspace:GetAttribute('ReadTime')")["values"]
    check(switched, "Edit restores its size when a simulated phone stops while idle")
    check(elapsed < 2.5, "idle Edit serves device calls without waiting for the driver", elapsed)
    check(read < 1.5, "idle Edit delivers local images without waiting for the driver", read)
    r = h("run", code="""local ts = game:GetService('TextService')
local p = Instance.new('GetTextBoundsParams')
p.Font, p.Text, p.Size, p.Width = Font.fromEnum(Enum.Font.Gotham), 'Sixteen green birds', 19, 180
local gui = Instance.new('ScreenGui', game.StarterGui)
local label = Instance.new('TextLabel', gui)
label.Size, label.Text, label.TextSize, label.FontFace = UDim2.fromOffset(p.Width, 39), p.Text, p.Size, p.Font
local size = ts:GetTextBoundsAsync(p)
local family = ts:GetFamilyInfoAsync('rbxasset://fonts/families/Arimo.json')
-- A label that already used the fallback font gets its own layout callback.
local deadline = os.clock() + 1
while label.TextBounds ~= size and os.clock() < deadline do task.wait() end
local actual = label.TextBounds
gui:Destroy()
return family.Name, actual == size or {actual = tostring(actual), expected = tostring(size)}""", timeout=10)
    check(r["values"] == ["Arimo", True], "an undrawn label updates when its font arrives", r)
    r = h("run", code="""local cp = game:GetService('ContentProvider')
local image = Instance.new('ImageLabel')
image.Image = 'rbxasset://textures/ArrowCursor.png'
cp:PreloadAsync({image, 'rbxasset://fonts/families/Montserrat.json'})
local loaded = cp:GetAssetFetchStatus(image.Image) == Enum.AssetFetchStatus.Success
local gui = Instance.new('ScreenGui', game:GetService('CoreGui'))
image.Size, image.Parent = UDim2.fromOffset(48, 48), gui
local deadline = os.clock() + 4
repeat task.wait() until image.IsLoaded or os.clock() >= deadline
deadline = os.clock() + 6
repeat task.wait(.1) until not image.IsLoaded or os.clock() >= deadline
local kept = image.IsLoaded
image.Image = ''
deadline = os.clock() + 2
repeat task.wait(.1) until not image.IsLoaded or os.clock() >= deadline
local cleared = not image.IsLoaded
gui:Destroy()
-- A second preload after Edit rests should use the renderer it still has.
local part = Instance.new("Part")
local decal = Instance.new("Decal", part)
decal.Texture = "rbxasset://textures/face.png"
cp:PreloadAsync({decal})
deadline = os.clock() + 4
task.delay(2.5, function()
    cp:PreloadAsync({decal})
    part:Destroy()
    workspace:SetAttribute("Preloaded", os.clock() < deadline)
end)
return loaded, kept, cleared""", timeout=15)
    check(r["values"][0], "plugins can preload assets before any draw", r)
    check(r["values"][1], "a visible image stays loaded while a plugin checks it", r)
    check(r["values"][2], "clearing the image releases its texture", r)
    time.sleep(4)
    check(h("run", code="return workspace:GetAttribute('Preloaded') == true")["values"] == [True], "a second preload finishes while Edit rests")
    check(recovery_copies(autosaves), "Studio recovered the first edits while the place was open")
    script_calls(h)
    camera_keys(h)
    recordings(h); forgotten_history(h); edit_that_runs(h); random_unions(h)
    counters(h, root)
    r = h("plugins", timeout=10)
    ids = {p["id"] for p in r["plugins"]}
    check({"user_Given.lua", "user_Given-2.lua"} <= ids and "Menu" in {b["text"] for b in r["buttons"]}, "staged plugin and its actions", r)
    check(ids.isdisjoint({"user_ReniumHeadless.lua", "user_ReniumHeadlessPid.lua"}), "the host helpers stay out of the plugin list", ids)
    r = h("run", code=OWN)["values"]
    told = [l["text"] for l in o.get("output", []) if "Barred.lua was not loaded" in l["text"]]
    check(r == [1, True, True] and {"user_Own.lua", "user_Deeper.lua", "user_Linked.lua"} <= ids and len(told) == 1, "the user's own plugins run, all but one that nobody may read", r, ids, told)
    open_panel(h, "Probe panel")
    file = root / "word.txt"
    file.write_text("from a file")
    h("input", panel="Probe panel", events=[{"mouse": "left", "at": "Load"}, {"wait": .5}], files=[str(file)])
    loaded = h("run", code="return workspace:GetAttribute('Word'), workspace:GetAttribute('Loaded')")["values"]
    check(loaded == ["typed", "from a file"], "plugin heard clicks and text and opened a file", loaded)
    fingers(h, "Probe panel")
    menu = h("press", id="Menu")["menu"]
    h("press", id=menu[0]["id"])
    check(h("run", code="return workspace:GetAttribute('Chosen')")["values"] == ["Second"], "plugin received its menu choice")
    h("press", id="Menu")
    h("input", on="edit", events=[{"mouse": "left", "at": [320, 180]}])
    left = h("run", code="task.wait() return workspace:GetAttribute('Chosen')")["values"]
    check(left == ["nothing"] and not h("plugins").get("menu"), "a click elsewhere closes the menu", left)
    menus_left(h, lambda k: h("run", code=f"return workspace:GetAttribute('{k}')")["values"][0])
    h("run", code=SCENE)
    script_completions(h)
    h("run", code=EDITOR + " E:FindScriptDocument(s):CloseAsync()")
    edit_tool(h)
    file_dialogs(h, root, file)
    plugin_asks(h, file)
    h("run", code="""workspace.Floor.Position = Vector3.new(0, -.5, 0)
Instance.new('Script', game.ServerScriptService).Source = 'print("server started")'
local p = Instance.new('Part', workspace) p.Name = 'Ball' p.Shape = Enum.PartType.Ball
p.Size = Vector3.new(2, 2, 2) p.Position = Vector3.new(0, 30, 0)""")
    import fcntl
    with place.open("rb") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        refused = h.refused("save", timeout=10)
        pending = autosaves / "Renium.rbxlx"
        check("another program" in refused and place.read_bytes() == held.read() and pending.exists() and b"Ball" in pending.read_bytes(),
              "a locked place leaves the finished save for recovery")
    h("save", timeout=10)
    check(not pending.exists(), "saving again clears the pending copy")
    check(b"Ball" in place.read_bytes() and not h("status")["unsaved"], "saved the edited XML place", changed_by(h))
    saved_place(h, studio, place)
    check(h("run", code="return game.Name")["values"] == [place.name], "Save keeps the place name")
    not_on_roblox(h)
    unsaved_edits(h)
    first_processes(h, root)
    saved_with_change(h, place)
    as_text(h, place)
    usb_stick(h, root)
    early_reader(h); binary = root / "場é.rbxl"
    h("save", path=str(binary))
    check(binary.read_bytes().startswith(b"<roblox!") and h("status")["place"] == str(binary), "Save As switches to the binary copy")
    deeper = root / "user/Plugins/more/Deeper.lua"; deeper.write_text(deeper.read_text() + " game:GetService('StudioTestService'):SetAttribute('Later', true)")
    # The first frame can be requested by the game before any host capture.
    started = h("play", mode="solo", timeout=15)
    answers = [started, h("run", on="client", code="task.delay(.1, function() print('player ready') end)")]
    heard = lambda: [(o["from"], o["text"]) for r in answers for o in r.get("output", []) if o["text"] in ("server started", "player ready")]
    end = time.monotonic() + 10  # A busy computer can print it late.
    while len(heard()) < 2 and time.monotonic() < end: answers.append(h("wait", seconds=.2))
    answers.append(h("wait", seconds=.4)); messages = heard()
    check(messages == [("server", "server started"), ("client", "player ready")], "Solo reports startup and delayed output exactly once", messages)
    early_read(h); not_luau(h); style_rules(h); cut_texts(h); turned_drag(h); modal_buttons(h); moved_text(h); board_text(h); surface_layout(h); server_hits(h); hidden_selection(h)
    solo_arguments(h); bare_hands(h); left_object(h)
    r = [h("run", on=on, code="return game:GetService('StudioTestService'):GetAttribute('TestRuns')")["values"] for on in ("server", "client")]
    check([1] in r, "a plugin finds its settings in a test", r)
    r = [h("run", on=on, code="return game:GetService('StudioTestService'):GetAttribute('Later')")["values"] for on in ("server", "client")]
    check([True] in r, "a test runs a plugin as its file is now, not as it was when the place was opened", r)
    command_bar("client")
    prints(h, "client")
    unseen_screenshot(h)
    # A late character takes the camera back even after the first green picture.
    h("wait", on="client", until=CHARACTER_SEEN, timeout=30)
    h("run", on="client", code="""local c, wall, sky = workspace.CurrentCamera, workspace.Wall, game.Lighting
sky.ClockTime, sky.Brightness, sky.Ambient, sky.OutdoorAmbient = 0, 0, Color3.new(), Color3.new()
c.CameraType, c.CFrame, c.Focus = Enum.CameraType.Scriptable, CFrame.new(0,900,20), CFrame.new(0,900,0)
wall.CFrame, wall.Material, wall.Color = CFrame.new(0,900,-4), Enum.Material.Plastic, Color3.new(1,1,1)
local lamp = Instance.new('PointLight', Instance.new('Attachment', wall))
lamp.Parent.Position, lamp.Color, lamp.Brightness = Vector3.new(0,0,4), Color3.new(0,1,0), 6""")
    h("capture", on="client", path=str(root / "lamp.png"), width=640, height=360)
    pixel = picture(root / "lamp.png").getpixel((320, 180))
    check(green(pixel), "the first picture shows the point light on the wall", pixel)
    show_screenshot(h, root)
    h("run", on="client", code="""local player = game.Players.LocalPlayer
local t = Instance.new("Tool")
t.Name, t.RequiresHandle, t.Parent = "Wand", false, player:WaitForChild("Backpack")""")
    command_bar("server")  # Input must reattach the viewport to the player.
    prints(h, "server")
    panel = lambda **kw: next(p["id"] for p in h("plugins", **kw)["panels"] if p["title"] == "Probe panel")
    check(panel() == panel(on="server"), "Solo lists plugins on the side of the command bar")
    h("input", on="client", events=[{"key": "One"}])
    h("wait", on="client", until="game.Players.LocalPlayer.Character:FindFirstChild('Wand') ~= nil", timeout=3)
    h("press", on="server", id="Panel")
    check(h("look", on="server", panel="Probe panel")["shows"], "a Solo toolbar press reaches the server from the client view")
    h("press", on="server", id="Panel")
    h("run", on="server", code="""local gui = Instance.new("ScreenGui", game:GetService("CoreGui"))
local button = Instance.new("TextButton", gui)
button.Size, button.Position, button.Text = UDim2.fromOffset(160, 50), UDim2.fromOffset(150, 90), "Test overlay"
button.Activated:Connect(function() workspace:SetAttribute("OverlayClicked", true) gui:Destroy() end)""")
    h("input", on="server", events=[{"mouse": "left", "at": "Test overlay"}])
    h("wait", on="server", until='workspace:GetAttribute("OverlayClicked")', timeout=3)
    r = h("capture", on="client", path=str(root / "back.png"), timeout=4)
    check(r["loaded"] and green(picture(root / "back.png").getpixel((320, 180))), "a picture shows the player again after a command on the server", r)
    h("run", on="server", code="""local c, sign = workspace.CurrentCamera, Instance.new("Part", workspace)
c.CameraType, c.CFrame = Enum.CameraType.Scriptable, CFrame.new(0, 950, 20)
local screen = Instance.new("ScreenGui", game:GetService("CoreGui"))
c:GetPropertyChangedSignal("ViewportSize"):Once(function()
    c:GetPropertyChangedSignal("ViewportSize"):Once(function()
        workspace:SetAttribute("RestoredWidth", screen.AbsoluteSize.X)
        screen:Destroy()
    end)
end)
sign.Anchored, sign.Size, sign.CFrame, sign.Material, sign.Color = true, Vector3.new(8, 8, 1), CFrame.new(0, 950, 0), Enum.Material.Neon, Color3.new(1, 0, 0)""")
    for on, sees, size in (("server", red, (640, 360)), ("server", red, (500, 300)), ("client", green, (640, 360))):
        r = h("capture", on=on, path=str(root / "side.png"), width=size[0], height=size[1], timeout=10); p = picture(root / "side.png")
        check(r["loaded"] and p.size == size and sees(p.getpixel((size[0] // 2, size[1] // 2))), f"a picture of Solo's {on} shows what its camera sees", r, p.size, p.getpixel((size[0] // 2, size[1] // 2)))
    width = h("run", on="server", code="return workspace:GetAttribute('RestoredWidth')")["values"]
    check(width == [640], "Solo's server sees the restored GUI when its camera changes back", width)
    film = beside(h, "capture", on="server", path=str(root / "watched.png"), width=320, height=180, frames=20, fps=20, timeout=5)
    h("run", on="client", code="return 1"); r = film(); check(r["frames"] == 20 and red(picture(root / "watched-00019.png").getpixel((160, 90))), "a recording of Solo's server goes on beside a command on the client", r)
    out_of_view(h, root); indoor(h, root); quiet(h, root)
    film = beside(h, "capture", on="client", path=str(root / "ended.png"), width=320, height=180, frames=600, fps=20, timeout=10)
    end = time.monotonic() + 10
    while not (root / "ended-00005.png").exists() and time.monotonic() < end: time.sleep(.05)
    h("run", on="server", code="task.delay(.65, function() game:GetService('StudioTestService'):EndTest(1) end)")
    error = h.refused("run", on="client", code="task.wait(30)", timeout=10)
    check("the test ended before the code did" in error, "ending a test interrupts a running client command", error)
    r = film(); check(5 < r["frames"] < 100, "a recording ends with its test", r)
    film = root / "film.png"
    recording = beside(h, "capture", path=str(root / "panel.png"), panel="Probe panel", width=200, height=120, frames=100, fps=5, linger=0)
    r = h("capture", path=str(film), width=320, height=180, frames=2, fps=5, sound=True, on="edit", timeout=10, linger=0)
    size = h("run", code="local v = workspace.CurrentCamera.ViewportSize return v.X, v.Y")["values"]
    h("finish", of="capture"); panel = recording()
    check(size == [640, 360], "the game gets its screen back while a panel is still being filmed", size)
    check((panel["width"], panel["height"]) == (200, 120), "panel capture has its own viewport", panel)
    check(r["frames"] == 2 and all((root / f"film-{n:05}.png").read_bytes()[:8] == b"\x89PNG\r\n\x1a\n" for n in range(2)), "Metal emitted both frames")
    if r.get("sound"):
        import wave
        with wave.open(r["sound"]) as wav:
            length = wav.getnframes() / wav.getframerate()
        first, last = ((root / f"film-{n:05}.png").stat().st_mtime for n in range(2))
        check(abs(length - (last - first + .2)) < .1, "the WAV includes the last frame at 5 fps", length, last - first)
    check(not h("status")["unsaved"], "capture leaves the saved place clean", changed_by(h))
    # Keep the renderer warm through a Solo that may still be loading textures at Stop.
    h("draw", on="edit", seconds=0)
    h("play", mode="solo", timeout=15); h("stop")
    check(h("capture", path=str(root / "after.png"), on="edit", linger=0)["loaded"], "Edit loads immediately after a short Solo")
    open_scripts(h)
    stopped_loading(h, root)
    h("play", mode="solo", timeout=15); h("wait", on="client", until=CHARACTER_SEEN, timeout=30)
    out_of_place(h); moving_effects(h, root); screen_after_picture(h, root, "client"); daylight(h, root); refused_sounds(h, root); restless_light(h, root); endless_speed_of_sound(h); sweep_along_nothing(h); joints_in_a_ring(h); moved_rigs(h, "server"); scene_counts(h)
    h("stop")
    check(h("run", code="return game.Name")["values"] == [binary.name], "Save As names the place after the new file")
    edit_after_save(h, root); screen_after_picture(h, root, "edit")
    edit_after_save(h, root, "workspace:AddTag('Saved')", 250)
    edit_after_save(h, root, "workspace.Terrain:FillBlock(CFrame.new(80,0,0), Vector3.one * 8, Enum.Material.Grass)", 260)
    h("run", code="""local saved = Instance.new('Folder', game:GetService('InsertService'))
workspace.CurrentCamera:GetPropertyChangedSignal('ViewportSize'):Once(function() saved:SetAttribute('Resized', true) end)""")
    h("save")
    job = h.ask("draw", seconds=30, on="edit", width=800, height=450, timeout=10, linger=0)
    h("finish", of="draw", on="edit")
    check(h.answer(job)["result"]["frames"] > 0, "finish ends a live draw")
    check(h("status")["unsaved"], "a callback changed a saved child of InsertService after save")
    r = h("draw", on="edit", seconds=0, linger=0)
    check(r["frames"] >= 2, "a zero-second draw includes the next frame", r)
    before = recovery_copies(autosaves)
    start_run(h)
    check(recovery_copies(autosaves) - before, "Studio made a fresh recovery copy before Run")
    tested(h, root, "server")
    h("stop")
    h("run", code='local p = workspace.Ball p.Name = "Rolling" p.Name = "Ball"')
    h("play", mode="run")
    h("stop")
    h("save", timeout=5)
    check(not h("status")["unsaved"], "Save completes after Studio skips an identical recovery copy")
    recovery_in_run(h, autosaves)
    saves_in_test(h, place)
    before = restore_after_save(h, autosaves)
    h("play", mode="run")
    check(recovery_copies(autosaves) - before, "Studio recovers the edit after a save before Run")
    film = beside(h, "capture", path=str(root / "run.png"), width=320, height=180, frames=600, fps=20, timeout=20)
    h("wait", seconds=.5); seen = h("run", code="return game:GetService('RunService'):IsServer()", timeout=5)["values"]; h("finish"); film()
    check(seen == [True], "a command that names no side reaches Run while it is filmed", seen)
    h("stop")
    h("run", code="""Instance.new("Script", game:GetService("ServerScriptService")).Source = [[
game:BindToClose(function() print("before unload") end)
game:BindToClose(function()
    if workspace:GetAttribute("Start") == "solo" then task.wait(.1) end
    error("closing failed")
end)
game.Close:Connect(function() print("after unload") end)]]""")
    for mode, args in (("run", 17), ("solo", 19)):
        h("prepare", mode=mode)
        before = recovery_copies(autosaves)
        h("run", code=f"workspace:SetAttribute('Start', '{mode}')")
        if mode == "solo":
            h("look", on="client")
        h.wait_play(f"Running({mode.title()})")
        # A plugin can start Play before the server can answer its first command.
        check(h("run", on="server", code="return game:GetService('StudioTestService'):GetTestArgs()")["values"] == [args], f"plugin started {mode}")
        check(recovery_copies(autosaves) - before, f"Studio recovers the edit before a plugin starts {mode}")
        h("wait", on="server", until="math.abs(workspace.Ball.Position.Y - 1) < .1 and math.abs(workspace.Ball.AssemblyLinearVelocity.Y) < .05", timeout=5)
        if mode == "solo":
            check(h("run", on="client", code="return game.Players.LocalPlayer ~= nil")["values"] == [True], "Solo has a player")
            moving_trail(h, root)
            # The server view must outlive the player's draw deadline.
            h("draw", on="client", seconds=.1, linger=1)
            expired_run(h)
            inputs(h)
            controllers(h)
            server_images(h)
            no_animation(h)
            moving_mesh(h, root)
            r = [h("run", on=on, code="return game:GetService('HttpService'):JSONEncode({1})")["values"] for on in ("client", "server")]
            check(r == [["[1]"]] * 2, "Studio does not stop to ask about a command with HttpService in it", r)
        keep = mode == "solo"
        h("run", code=EDIT_SCRIPT)
        if mode == "solo":
            h("run", on="client", code=PRINT_LAST)
            error = h.refused("run", on="server", code="task.wait(30)", timeout=.5)
            check("timed out" in error, "Stop has to reach a busy server", error)
        stopped = h("stop", timeout=15, keepScripts=keep)
        messages = [o["text"] for o in stopped.get("output", []) if o["from"] == "server" and o["text"].endswith(" unload")]
        check(messages == ["before unload", "after unload"], f"{mode} keeps server output through Close", messages)
        closing_error(h, stopped, mode, mode == "solo" and "client")
        warned = any("keepScripts" in o["text"] for o in stopped.get("output", []))
        check(warned != keep and h("run", code=EDITED)["values"] == [keep], f"Stop handles script edits in {mode}", stopped)
        check(h("status")["play"] == "Stopped", f"stop ends the plugin's {mode}")
    check("no test session is running" in h.refused("stop"), "a second Stop reports that the test is over")


def behind_scripted(h):
    """Play right behind a script's server test, whose server speaks to the driver only after the script has its result."""
    home, = Path(h.p.args[2]).glob(f"s-{h.p.pid:x}-*")
    def said(): return (home / "test-processes").read_text().split() if (home / "test-processes").exists() else []
    def hold(old, end):
        while time.monotonic() < end:
            lines = said()
            if lines != old and "ending" in lines:
                try: os.kill(int(lines[0]), signal.SIGSTOP); time.sleep(.5); os.kill(int(lines[0]), signal.SIGCONT)
                except ProcessLookupError: pass
                return
            time.sleep(.001)
    for _ in range(3):
        t = threading.Thread(target=hold, args=(said(), time.monotonic() + 60)); t.start()
        r = h("run", on="edit", code="return game:GetService('StudioTestService'):ExecuteMultiplayerTestAsync(1, 6)", timeout=60)["values"]
        try: h("play", mode="solo", timeout=60); h("stop", timeout=60); why = r
        except RuntimeError as e: why = str(e)
        t.join(); check(why == [7], "Play starts right behind a script's server test whose server still leaves", why)


def mac_tests(h, root):
    # Device simulation can stop the slider from tracking Edit for this session.
    h("play", mode="solo")
    phone_input(h)
    h("stop")
    cut_early(h, root)
    early_ends(h)
    behind_scripted(h)
    script_server(h)
    long_step(h)
    early_leave(h)
    dying_player(h)
    stuck_play(h)
    standing(h)
    headset(h, root)


def mac_players(h, root):
    home, = Path(h.p.args[2]).glob(f"s-{h.p.pid:x}-*")
    autosaves = home / "Library/Application Support/Roblox/RobloxStudio/AutoSaves"
    h("press", id="Probe panel")
    # A device change saves the editor's plugin directory. Each player still needs its own.
    h("run", code="""local devices = game:GetService("StudioDeviceSimulatorService")
devices:SetDeviceAsync(devices:GetDeviceListAsync()[1])
devices:StopSimulationAsync()""")
    multiplayer(h, root, lambda: recovery_copies(autosaves))
    homes = [home] + [home / f"p{p['pid']}" for p in h("status")["processes"] if p["name"] != "edit"]
    check(all(not (p / "Library/Roblox/tmp-capture-storage").is_symlink() for p in homes), "a new Studio cannot clear another's screenshots")
    h("run", on="edit", code="workspace:SetAttribute('Beside', true)")
    h("save", timeout=30)
    check(not h("status")["unsaved"], "the editor saves while a separate server runs")
    shown = h("look", panel="Probe panel", on="edit")["shows"]
    check(any(w.get("text") == "Take" for w in shown), "the Edit panel stays available beside the players", shown)
    replace_player(h)
    last = h("run", on="client3", code="task.defer(function() game:GetService('StudioTestService'):LeaveTest() end) return true")["values"]
    check(last == [True], "a player that leaves just after its command returns still answers", last)
    cut(h, root, "client2")
    s = h("status")
    check(s["play"] == "Stopped" and [p["name"] for p in s["processes"]] == ["edit"], "the server and clients have left", s)
    no_server_place(h, home / "Documents/Roblox/server.rbxl")
    left_place(h)
    outside_edit(h, root / "place.rbxlx")
    indoor(h, root, "edit")


def studio_scripts(h, sid):
    def call(tool, **args): return h(tool, studio_id=sid, datamodel_type="Edit", **args)["text"]
    path = "ServerScriptService.StudioQueryTest"
    call("multi_edit", file_path=path, className="ModuleScript", edits=[
        dict(old_string="", new_string="-- sample\n\nreturn 'old old'"),
        dict(old_string="old", new_string="changed", replace_all=True)])
    why = h.refused("multi_edit", studio_id=sid, datamodel_type="Edit", file_path=path,
                    edits=[dict(old_string="changed", new_string="bad"), dict(old_string="absent", new_string="")])
    line = call("script_read", target_file=path, should_read_entire_file=False, start_line_one_indexed=3, end_line_one_indexed_inclusive=3)
    check(why and line.strip() == "3→return 'changed changed'", "a failed later edit leaves the first unapplied", line)
    check(path in call("script_search", keywords="querytest") and path in call("script_grep", query="changed%s+changed"), "search by name and pattern")
    tree = call("search_game_tree", path="ServerScriptService", keywords="querytest", instance_type="LuaSourceContainer", max_depth=1, head_limit=1)
    check(json.loads(tree)[0]["fullPath"] == path and json.loads(call("inspect_instance", path=path))["className"] == "ModuleScript", "inspect a filtered tree", tree)
    # Keep this deterministic, including in suites without a connection to the Creator Store.
    search = h("search_asset", studio_id=sid, scope="auto", query="wind", includeSources=["creator_store"],
               excludeSources=["creator_store"], assetType="Audio", groupId="1", groupName="Group",
               maxResults=2, verifiedCreatorsOnly=True, priceFilter="free", minPriceCents=0,
               maxPriceCents=0, audioMinDuration=1, audioMaxDuration=15, facets=["air"], tags=["wind"])
    check(search["resultCount"] == 0 and not search["searchSources"], "an excluded source is never searched")
    asset = h("insert_asset", studio_id=sid, assetId="12345678", assetType="Audio", assetName="Wind", parentPath=path)
    sound = json.loads(call("inspect_instance", path=path+".Wind"))
    check(asset["insertedInstances"][0]["className"] == "Sound" and sound["properties"]["SoundId"] == "rbxassetid://12345678", "insert an asset at the exact parent")
    check("HTTP" in h.refused("upload_image", studio_id=sid, imagePaths=["file:///example.png"]), "an upload cannot read local paths")
    h("run", code=f"game.{path}:Destroy()")


def save_receiver():
    got = []
    busy, release = threading.Semaphore(0), threading.Event()

    class Store(BaseHTTPRequestHandler):
        def do_GET(self): busy.release(); release.wait(60); self.send_response(200); self.end_headers()
        def do_POST(self): got.append(self.rfile.read(int(self.headers["Content-Length"])).decode()); self.send_response(200); self.end_headers()
        def log_message(self, *a): pass
    web = ThreadingHTTPServer(("127.0.0.1", 0), Store); threading.Thread(target=web.serve_forever, daemon=True).start()
    return web, got, busy, release


def last(h, root, sid):
    """A game that saves something after `stop`. Its place is closed right behind that."""
    web, got, busy, release = save_receiver(); http = "game:GetService('HttpService')"
    h("run", on="edit", code=f"if not {http}.HttpEnabled then {http}.HttpEnabled = true end Instance.new('Script', game:GetService('ServerScriptService')).Source = [[game:BindToClose(function() task.wait(2) {http}:PostAsync('http://localhost:{web.server_port}/', 'saved') print('last save') end)]]")
    if sys.platform == "darwin":
        try:
            h("run", code=f"game:GetService('StudioTestService'):SetAttribute('WebPort', {web.server_port})", timeout=5)
            # None is answered before the last has come. Beside other Studios the last took 2.5 s and once over 5.
            check(all(busy.acquire(timeout=20) for _ in range(5)), "all five web requests can run beside the Mac's command channel")
        finally:
            release.set()
    h("start_stop_play", studio_id=sid, is_start=True)
    record = dict(studio_id=sid, datamodel_type="Client")
    h("video_capture", **record, is_start=True)
    check("Client" in h("get_studio_state", studio_id=sid)["datamodel_types"], "Studio sees the Solo client")
    why = h.refused("character_navigation", studio_id=sid, datamodel_type="Client", instance_path="Workspace.MissingTarget", x=0, y=0, z=0, speed_multiplier=2)
    check(why, "a missing navigation target never sends the character to default coordinates")
    movie = h("video_capture", **record, is_start=False)
    path = Path(movie["artifacts"]["video"])
    with path.open("rb") as f:
        check(movie["frames"] and f.read(12)[8:] == b"AVI ", "video closes after other requests")
    path.unlink()
    return got, h("stop")


def interrupt_open(exe, root, mode):
    # Use a stand-in for Studio so a regression cannot interrupt a real sign-in.
    with tempfile.TemporaryDirectory(dir=root) as folder:
        stub = Path(folder)
        studio = stub / "studio"
        studio.write_text('#!/bin/bash\ntouch "$0.ready"\nread -t 5 < "$0.go" && touch "$0.done"\n')
        studio.chmod(0o700)
        os.mkfifo(stub / "studio.go")
        # A proxy can be the only route to Roblox. Deny direct HTTPS only to this fixture.
        policy = '(version 1)(allow default)(deny network-outbound (remote tcp "*:443"))'
        with open(stub / "studio.go", "r+b", buffering=0) as go, subprocess.Popen(
            ["/usr/bin/sandbox-exec", "-p", policy, exe, "--bundle", folder, mode],
            env=dict(os.environ, HTTPS_PROXY=Way().env["HTTPS_PROXY"], RENIUM_BROWSER="/usr/bin/true", RENIUM_ISOLATE_DIR="none"),
            start_new_session=True, stderr=subprocess.DEVNULL
        ) as p:
            while not (stub / "studio.ready").exists() and p.poll() is None:
                time.sleep(.01)
            check((stub / "studio.ready").exists(), f"{mode} can use a proxy without direct HTTPS")
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGTERM)
                # Studio takes a moment longer than a program that would end it at once.
                time.sleep(.5)
            go.write(b"go\n")
            p.wait(10)
            check((stub / "studio.done").exists() and not list(stub.glob("s-*")),
                  f"an interrupted {mode} lets Studio finish and removes its session", p.returncode)


def killed_in_save(exe, bundle, root):
    """Somebody ends the driver while Studio writes the place. What nobody saved is in a copy then."""
    place = root / "cut.rbxlx"; place.write_text('<roblox version="4"></roblox>'); note = root / "port.json.recovered"; note.unlink(missing_ok=True)
    h = Program(exe, bundle, root, "--no-plugins"); h("open", path=str(place), timeout=90)
    h("run", code="for _ = 1, 40000 do Instance.new('Folder', game.ServerStorage) end Instance.new('Folder', game.ServerStorage).Name = 'LastEdit'", timeout=60)
    h.ask("save"); end = time.monotonic() + 20
    while not list(Path(bundle).glob(f"s-{h.p.pid:x}-*/saving")) and time.monotonic() < end: time.sleep(.005)
    time.sleep(.03); h.p.kill(); h.p.wait(); h.port.unlink(); half = "LastEdit" not in text_of(place); end = time.monotonic() + 60
    while not note.exists() and time.monotonic() < end: time.sleep(.1)
    told = json.loads(text_of(note)) if note.exists() else {}; note.unlink(missing_ok=True); there = None
    if told:
        h = Program(exe, bundle, root, "--no-plugins")
        try: h("open", path=str(place), changes=told["copy"], timeout=90); there = h("run", code="return game.ServerStorage:FindFirstChild('LastEdit') ~= nil, #game.ServerStorage:GetChildren()")["values"]
        finally: h("close"); h.p.wait(30)
    check(half and there == [True, 40001], "a driver that is killed during a save leaves the changes in a copy", half, told, there)


def ended_studio(exe, bundle, root):
    """Somebody ends the Mac's Studio itself with `kill` while a test runs. It keeps what nobody saved and goes."""
    place = root / "kill.rbxlx"; place.write_text('<roblox version="4"></roblox>'); note = root / "port.json.recovered"; there = None
    h = Program(exe, bundle, root, "--no-plugins"); h("open", path=str(place), timeout=90); h("play", mode="solo", timeout=60); h("stop")
    h("run", code="Instance.new('Folder', game.ServerStorage).Name = 'LastEdit'"); h("play", mode="solo", timeout=60)
    pid = next(p["pid"] for p in h("status")["processes"] if p["name"] == "edit"); at = time.monotonic(); os.kill(pid, signal.SIGTERM)
    try: h.p.wait(30)
    except subprocess.TimeoutExpired: ended(h)
    took, said, told = time.monotonic() - at, json.loads(text_of(h.port)).get("error") if h.port.exists() else None, json.loads(text_of(note)) if note.exists() else {}
    left = h.leftovers(bundle); check(not left, "nor does it leave anything else", left)
    h.port.unlink(missing_ok=True)  # What it says of the end stays there.
    if told:
        h = Program(exe, bundle, root, "--no-plugins")
        try: h("open", path=str(place), changes=told["copy"], timeout=90); there = h("run", code="return game.ServerStorage:FindFirstChild('LastEdit') ~= nil")["values"]
        finally: h("close"); h.p.wait(30)
    # An earlier recovery copy can survive even if Studio crashes during the last save.
    check(took < 20 and f"Studio exited (exit status: {128 + signal.SIGTERM})" in str(said) and there == [True],
          "a Studio that somebody ends leaves the changes in a copy", took, said, told, there)


def supplied(root):
    """The plugins of a Studio in this folder: one it finds there, and two that are given to it."""
    given, namesake = root / "Given.lua", root / "namesake/Given.luau"
    namesake.parent.mkdir(); namesake.write_text("local one = 1")
    if sys.platform == "darwin": given.write_text(START + PLUGIN + WORK + MAC_PLUGIN)
    else:
        # Even an empty profile file can hide every switch in the bundle.
        settings = root / "AppData/Local/Roblox/ClientSettings/ClientAppSettings.json"
        settings.parent.mkdir(parents=True, exist_ok=True)
        with settings.open("x") as f: f.write("{}")
        own = root / "Roblox/Plugins"; own.mkdir(parents=True); (own / "Own.lua").write_text(PLUGIN, "utf8")
        given.write_text(START + """local g = plugin:CreateDockWidgetPluginGui('Given', DockWidgetPluginGuiInfo.new(Enum.InitialDockState.Float, false, true)) g.Title = 'Given'
g.WindowFocused:Once(function() workspace:SetAttribute('Opened', true) end)
g.PluginDragDropped:Connect(function(d) workspace:SetAttribute('Drop', d.Data) end)
local bar = plugin:CreateToolbar('Second')
bar:CreateButton('Given', '', '', 'Given').Click:Connect(function() g.Enabled = not g.Enabled end)""" + WORK)
    return "--plugin", str(given), "--plugin", str(namesake)


def ended(h):
    if h.p.poll() is not None: return
    # On the Mac Studio saves its session first, even if a check raised.
    if sys.platform == "darwin": h("close"); h.p.wait(30)
    else: h.p.kill()


def scene(part):
    """That part in a Studio of its own, with the scene as it stands after the first edits."""
    @functools.wraps(part)
    def run(exe, bundle, root):
        h = Program(exe, bundle, root, *supplied(root))
        try:
            place = root / "place.rbxlx"; place.write_text(PLACE % "")
            h("open", path=str(place), timeout=90)
            h("run", code="workspace:SetAttribute('Word', 'typed') " + SCENE)
            part(h, root)
            h("close"); h.p.wait(100)
        finally: ended(h)
    return run


@contextlib.contextmanager
def starts_without_a_line(exe, bundle, root):
    """Studio takes Roblox's settings from another one that is open on the computer. Then the first that it asks is where to sign in, and it ended itself where that failed.
    The line is there again after what is done meanwhile, and is never cut after it: the sign-in goes this way, too."""
    root.mkdir(); place = root / "place.rbxlx"; place.write_text(PLACE % ""); way = Way(); way.gone = True
    h = Program(exe, bundle, root, "--no-plugins", env=dict(way.env, NO_PROXY="localhost,127.0.0.1"))
    try:
        opened, began = h.ask("open", path=str(place), timeout=90), time.monotonic(); yield
        time.sleep(max(0, began + 3 - time.monotonic())); way.gone, back = False, time.monotonic(); opened = h.answer(opened); took = time.monotonic() - back
        check("result" in opened and took < 20, "a place asked for without a connection opens once the line is back, beside another Studio", took, opened)
        h("close"); h.p.wait(30)
    finally: ended(h)


def closes(exe, bundle, root):
    """A program ends while somebody still waits for it, and the next one finds everything in order."""
    given = Path(supplied(root)[1]); name = f"server{9000000 + os.getpid() % 90000}.rbxl"
    way = Way(); h = Program(exe, bundle, root, "--no-plugins", idle=2, env=dict(way.env, RENIUM_TEST_PLACE=f"%1/{name}"))
    try:
        # Studio moves an older Lighting on at the first opening. One that a new file got from Studio itself it only moves on at the second.
        place = root / ("long " * 30 + "name.rbxlx"); place.write_text(PLACE % '<Item class="Lighting"><Properties><string name="Name">Lighting</string></Properties></Item>')
        h("open", path=str(place), timeout=90)
        with starts_without_a_line(exe, bundle, root / "away"):
            check(not h("plugins")["plugins"], "--no-plugins leaves the user's plugins out")
            edit_services(h)
        lost_line(h, root, way)
        one_server_away(h, root, way)
        unsaved_edits(h)
        saved_with_change(h, place)
        folder = ctypes.create_unicode_buffer(300); ctypes.windll.shell32.SHGetFolderPathW(None, 0x1c, None, 0, folder)
        no_server_place(h, Path(folder.value, "Roblox", name))
        folder = f"renium-headless-{h.p.pid}-*/AutoSaves"
        for copies in root.glob(folder): shutil.rmtree(copies)
        h("run", code="workspace.Gravity += 10")
        h("play", mode="run")
        check(recovery_copies(root, folder), "--no-plugins still keeps a recovery copy, of a place with a long name and after somebody cleared the temporary files")
        h("stop"); held_copy(h, root, folder); h("play", mode="run")
        h("run", on="server", code="game:BindToClose(function() task.wait(.4) print('done saving') end)")
        draw = h.ask("draw", seconds=2.2, width=320, height=180)
        close = h.ask("close")
        h.socket.shutdown(socket.SHUT_WR)
        drawn, closed = h.answer(draw), h.answer(close)
        check("result" in drawn and "result" in closed, "a client that finished sending gets both replies past the idle limit")
        check(any(o["text"] == "done saving" and o["from"] == "server" for o in closed.get("result", {}).get("output", [])), "close waits for the running game's save", closed)
        h.p.wait(30)
        profile = root / "shared"
        original = profile / "Plugins" / given.name
        original.parent.mkdir(parents=True)
        original.write_text("-- stored")
        h = Program(exe, bundle, root, "--plugin", str(given), profile=profile)
        h("open", path=str(place), timeout=90)
        check(any(b["text"] == "Given" for b in h("plugins")["buttons"]), "the supplied plugin takes precedence")
        check(not h("status")["unsaved"], "reopening the previous editor's save leaves it clean")
        check(original.read_text() == "-- stored", "the next editor keeps its own plugin")
        copy, = root.glob(f"renium-headless-{h.p.pid}-*/Plugins/{given.name}")
        try: copy.unlink()
        except PermissionError: pass
        check(copy.exists(), "the plugin stays for the next test when somebody clears the temporary files")
        own, h.link = h.link, h.connect(); n = h.ask("play", mode="solo"); busy, h.link = h.link, own
        time.sleep(.3); h("close"); h.link = busy; cut = h.answer(n)
        # A quick Play or Open can finish before Close or during its one second of grace. A busy computer may take one more.
        def interrupted_or_done(reply, asked):
            return "closed the place" in str(reply.get("error")) or (reply.get("result") or {}).get("ms", 9999) < (asked + 2) * 1000
        check(interrupted_or_done(cut, .3), "close does not wait for a Play of another connection that is still starting", cut)
        h.p.wait(30)
        # This one takes longer to open than that.
        place.write_text(PLACE % ('<Item class="ServerStorage"><Properties><string name="Name">ServerStorage</string></Properties>' + '<Item class="Folder"></Item>' * 200000 + "</Item>"))
        h = Program(exe, bundle, root); own, h.link = h.link, h.connect()
        n = h.ask("open", path=str(place), timeout=90); busy, h.link = h.link, own
        time.sleep(1); t = time.monotonic(); h("close"); h.link = busy; cut = h.answer(n); h.p.wait(30); t = time.monotonic() - t
        check(interrupted_or_done(cut, 1) and t < 15, "close does not wait for an open of another connection", cut, t)
    finally: ended(h)


def main(exe, bundle, root):
    root.mkdir(parents=True, exist_ok=True)
    # The first Studio goes through these one after the other. The rest runs beside it, each part in a folder of its own.
    if sys.platform == "darwin":
        interrupt_open(exe, root, "--try")
        interrupt_open(exe, root, "--sign-in")
        own_plugins(root)
        parts = (mac,)
        rest = [scene(mac_tests), killed_in_save, ended_studio], [scene(mac_players), scene(long_work), late_save, comes_back]
    else:
        parts = edit, plugins
        rest = [scene(solo), scene(players)], [scene(others)], [scene(long_work), closes], [killed_driver, late_save, comes_back]
    neighbors = [root / name for name in ("port.part", "film-00000.part", "film.part")]
    stale = root / "renium-headless-4294967295"
    stale.mkdir()
    neighbors.append(stale / "keep.txt")
    for path in neighbors:
        with path.open("xb") as f: f.write(b"unrelated")
    at = time.monotonic()

    def told(part): print(f"{part.__name__}: {time.monotonic() - at:.0f} s\n", end="")

    def in_turn(parts):
        for part in parts:
            own = root / part.__name__; own.mkdir()
            try: part(exe, bundle, own)
            except Exception as e: check(False, f"{part.__name__}: {type(e).__name__} {e}")
            told(part)
    with futures.ThreadPoolExecutor() as pool:
        beside = [pool.submit(in_turn, parts) for parts in rest]
        h = Program(exe, bundle, root, *supplied(root))
        try:
            check("timed out" in h.refused("adapter", timeout=0), "an expired adapter query leaves a retry")
            sid = h("list_roblox_studios")["studios"][0]["id"]
            for listing, lookup in (("list_skills","skill"), ("list_roblox_skills","get_roblox_skill")):
                index = h(listing, studio_id=sid)["text"]
                check("<name>rbx-docs-search</name>\n    <source>Roblox</source>" in index and "<description>" in index and "http_get" in
                      h(lookup, studio_id=sid, skill_name="rbx-docs-search")["text"], "read a listed skill before opening a place")
            unit = h("tools/call", name="get_roblox_skill", arguments=dict(studio_id=sid, skill_name="rbx-unit-test"))
            body = unit["content"][0]["text"]
            check(unit["structuredContent"]["skillName"] == "rbx-unit-test" and "```lua" in body and "script_read" in body and "{ToolNames." not in body,
                  "the installed Studio guide includes its Luau examples and expanded tool names")
            check("rbx-" in h.refused("create_skill", studio_id=sid, skill_name="rbx-new", skill_description="Tests a skill.", skill_body="Test"),
                  "personal skills cannot use the Roblox prefix")
            check("read-only" in h.refused("edit_skill", studio_id=sid, skill_name="rbx-docs-search", new_name="docs", new_description="Tests a skill.", new_skill_body="Test"),
                  "renaming cannot edit a built-in skill")
            check("query" in h.refused("get_best_practices", studio_id=sid, query=["Part"], area="physics"),
                  "validate a best practices query before contacting Roblox")
            check(h.refused("http_get", studio_id=sid, url="https://create.roblox.com/docs/../other.md", query="Part",
                            context_lines=2, return_full=True), "a documentation request stays within the docs tree")
            check(h.refused("submit_feedback", studio_id=sid, feedback=" "), "empty feedback stays local")
            for kind in ("explore", "playtest", "screen_capture", "unit_test"):
                check("task is missing" in h.refused("subagent", studio_id=sid, subagent_type=kind, task=" ",
                      description="Testing a menu", context="Menu"), f"an empty {kind} task cannot start work or contact a model")
            a = h("adapter"); check(a["name"] and a["graphics_card"] in (True, False), "adapter names what draws, before a place is open", a)
            for part in parts: part(h, root); told(part)
            for path in neighbors: check(path.exists() and path.read_bytes() == b"unrelated", f"kept {path.name}")
            check(h("initialize")["serverInfo"]["name"] == "rodium", "MCP identifies Rodium")
            r = h("tools/call", name="status", arguments={}); check(json.loads(r["content"][0]["text"])["play"] == "Stopped" and not r["isError"], "the same as an MCP server", r); tools = h("tools/list")["tools"]
            for name in ("play", "prepare"):
                clients = next(t for t in tools if t["name"] == name)["inputSchema"]["properties"]["clients"]
                check((clients["minimum"], clients["maximum"]) == (1, 100), f"{name} takes 1 to 100 clients", clients)
            sid = json.loads(h("tools/call", name="list_roblox_studios")["content"][0]["text"])["studios"][0]["id"]
            command = dict(datamodel_type="Edit", code="print('studio-output-42') return 42", timeout=15)
            for target in ("wrong", sid):
                reply = h("tools/call", name="execute_luau", arguments=dict(command, studio_id=target))
                check(reply["isError"] == (target != sid), "target the listed Studio", reply)
            log = h("tools/call", name="get_console_output", arguments=dict(studio_id=sid))
            check(log["content"][0]["text"].count("studio-output-42") == 1, "read the previous command's output once")
            studio_scripts(h, sid)
            view = "local c=workspace.CurrentCamera return c.CameraType.Name,tostring(c.CFrame),tostring(c.Focus)"
            before = h("run", code=view, on="edit")["values"]
            shot = h("screen_capture", studio_id=sid, datamodel_type="Edit", capture_id="reference",
                     camera_position=[15,16,20], look_at_position=[0,5,0])
            check(h("run", code=view, on="edit")["values"] == before, "a temporary camera restores its focus too")
            picture_path = shot["path"]
            image = h("store_image", studio_id=sid, filePath=picture_path)["text"]
            check(image.startswith("IMAGEID_"), "keep an image for generation")
            Path(picture_path).unlink()
            generation(h, sid, image)
            got, stopped = last(h, root, sid)
            if mac in parts:
                for wait in .15, 1, 5:  # Studio has not even taken it by then on a busy Mac.
                    late = h.refused("run", on="edit", code="task.wait(30)", timeout=wait)
                    if "may still run" in late: break
                check("may still run" in late, "Edit can have a command in progress at close", late)
            else:
                # Close while the next Play is waiting on this game's save.
                late = h.refused("play", mode="solo", timeout=.15)
                check("timed out" in late, "the next Solo waits for the last save", late)
            status = h("status")
            close = h.ask("close")
            # A client scheduled after the program exits must still get the last reply.
            h.p.wait(100)
            printed = [o["from"] for r in (stopped, status, h.answer(close)["result"]) for o in r.get("output", []) if o["text"] == "last save"]
            check(got == ["saved"], "close waits for what a game saves in its last moment", got)
            check(printed == ["server"], "close delivers the server's last line once", printed)
            check(h.p.returncode == 0 and not (root / "port.json").exists(), "close ends the program"); left = [p.name for p in root.glob("*") if p.suffix == ".lock" or p.name.startswith("renium-logs")] + [p.name for p in Path(bundle).glob(f"s-{h.p.pid:x}-*")] + h.leftovers(bundle); check(not left, "nothing is left behind", left)
            if mac in parts:
                # A late reply of the network may still be written after it.
                closed = [line for line in (root / "trace.log").read_text().splitlines() if "closed Studio (" in line]
                check(closed and "closed Studio (exit status: 0)" in closed[-1], "Studio exits normally with a pending Edit command", *closed[-1:])
                own_again(exe, bundle, root)
            for part in beside: part.result()
            offered = {t["name"] for t in tools} | {f"{t['name']} {p}" for t in tools for p in t["inputSchema"]["properties"]} | {f"event {p}" for t in tools if t["name"] == "input" for p in t["inputSchema"]["properties"]["events"]["items"]["properties"]}
            check(offered - NEVER <= SEEN, "every request it offers was used here; not:", offered - NEVER - SEEN); unsaid = {s for s in SEEN - offered if "/" not in s and s != "initialize"}; check(not unsaid, "its list names everything it takes; not:", unsaid)
        except Exception as e: check(False, f"{type(e).__name__} {e}")
        finally: ended(h)
    if sys.platform == "darwin": automatic_again(bundle)
    # Whoever plays is not told of this. Only the trace has it.
    faults = [t[i:i + 900] for f in root.rglob("trace.log*") if (i := (t := f.read_text(errors="replace")).find("clean-up after a test failed")) >= 0]
    check(not faults, "Studio cleans up after every test without a fault", *faults)
    print(len(BAD), "failed,", f"{time.monotonic() - at:.0f} s"); return bool(BAD)


if __name__ == "__main__": sys.exit(main(*sys.argv[1:3], Path(sys.argv[3] if len(sys.argv) > 3 else tempfile.mkdtemp()).resolve()))
