"""With the real engine, and fake.c in xinput1_4.so: Play finds the game pad that is there from the start, its A button and its left stick.
live.sh NAME engine.py --engine studio --needs play --place X/run/live/mock.rbxlx"""
import os
from pathlib import Path
import win32con as wc
import drive
pads = Path("Z:/tmp/pads-" + os.environ["LIVE_RUN"]); pads.mkdir(exist_ok=True); os.environ["SDL_JOYSTICK_DIRECTINPUT"] = "0"  # as the package's start script does
pad = "id 45e 28e 114\n" + "".join(f"key {k:x}\n" for k in (*range(0x130, 0x132), 0x133, 0x134, 0x136, 0x137, *range(0x13a, 0x13f))) + "abs 0 {x} -32768 32767\nabs 1 0 -32768 32767\nabs 2 0 0 255\nabs 3 0 -32768 32767\nabs 4 0 -32768 32767\nabs 5 0 0 255\nabs 10 0 -1 1\nabs 11 0 -1 1\n"


def now(x=0, more=""):
    (pads / "event3.txt").write_text(pad.format(x=x) + more, newline="\n")
    with open(pads / "event3", "ab") as f: f.write(bytes(24))


now()
script = "local u = game:GetService('UserInputService') local function pad(g) print('pad is', g.Name) end for _, g in u:GetConnectedGamepads() do pad(g) end u.GamepadConnected:Connect(pad) u.InputBegan:Connect(function(i) print('pressed', i.KeyCode.Name) end) u.InputChanged:Connect(function(i) if i.KeyCode == Enum.KeyCode.Thumbstick1 and i.Position.X > .9 then print('stick', 'right') end end)"


def steps(app):
    with app.step("Play finds the pad"):
        app.click("output.command"); app.type(f'local s = Instance.new("LocalScript") s.Source = "{script}" s.Parent = game.StarterPlayer.StarterPlayerScripts'); app.key(wc.VK_RETURN, wc.VK_CONTROL)
        app.key(wc.VK_F5); app.output("pad is Gamepad1", 30)
    with app.step("its A button"): now(more="down 130\n"); app.output("pressed ButtonA"); now()
    with app.step("its left stick"): now(32767); app.output("stick right"); now()
    app.shot("pad"); app.key(wc.VK_F5, wc.VK_SHIFT)
