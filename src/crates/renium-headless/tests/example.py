"""Runs the example of docs/HEADLESS.md with the real engine and checks every answer and the picture.

    python example.py RELEASE        RELEASE holds bin/renium-headless.exe and the engine bundle
    LIVE_DRIVER=HASH live.sh NAME example.py --engine studio --needs headless:4

Exit code 0 when all of it is right."""
import json, os, subprocess, sys, tempfile
from pathlib import Path
from PIL import Image

EXAMPLE = r"""{"id":1,"method":"open","params":{"path":"place.rbxlx"}}
{"id":2,"method":"run","params":{"code":"local floor = Instance.new('Part') floor.Anchored = true floor.Size = Vector3.new(128, 1, 128) floor.Position = Vector3.new(0, -0.5, 0) floor.Parent = workspace local b = Instance.new('Part') b.Name = 'Ball' b.Shape = 'Ball' b.Position = Vector3.new(24, 100, 0) b.Parent = workspace return b.Position.Y"}}
{"id":3,"method":"play","params":{"mode":"server","clients":2}}
{"id":4,"method":"wait","params":{"on":"server","until":"#game.Players:GetPlayers() == 2 and workspace.Ball.Position.Y < 5"}}
{"id":5,"method":"run","params":{"on":"server","code":"return #game.Players:GetPlayers(), workspace.Ball.Position.Y"}}
{"id":6,"method":"wait","params":{"on":"client2","until":"workspace:FindFirstChild('Ball') and workspace.Ball.Position.Y < 5"}}
{"id":7,"method":"run","params":{"on":"client2","code":"return game.Players.LocalPlayer.Name, workspace.Ball.Position.Y"}}
{"id":8,"method":"status"}
{"id":9,"method":"capture","params":{"on":"client1","path":"client1.png"}}
{"id":10,"method":"stop"}
{"id":11,"method":"close"}
"""
EMPTY = '<roblox version="4"></roblox>'


def check(program, *options):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        folder = Path(folder)
        # Without AppData/Local NVIDIA's driver takes C:\ for its cache.
        (folder / "AppData/Local").mkdir(parents=True)
        env = os.environ | {k: str(folder) for k in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP")}
        env.pop("RENIUM_ISOLATE_DIR", None)
        place = folder / "place.rbxlx"
        place.write_text(EMPTY)
        run = subprocess.run([str(program), *options], input=EXAMPLE, capture_output=True, text=True,
                             encoding="utf8", env=env, cwd=folder, timeout=140,
                             creationflags=0x08000000 if os.name == "nt" else 0)  # no console window
        print(run.stdout, run.stderr, flush=True)
        answers = [json.loads(line) for line in run.stdout.splitlines()]
        assert run.returncode == 0 and [a["id"] for a in answers] == list(range(1, 12)), "not every request was answered"
        assert not [a for a in answers if "error" in a], "a request failed"
        assert place.read_text() == EMPTY, "the example changed the place on disk"
        results = [a["result"] for a in answers]
        assert results[1]["values"] == [100], "the ball's height before the test"
        players, height = results[4]["values"]
        assert players == 2 and 0 < height < 5, "the server's players and ball"
        name, seen = results[6]["values"]
        assert name == "Player2" and abs(seen - height) < 5, "the client's name and ball"
        assert [p["name"] for p in results[7]["processes"]] == ["edit", "server", "client1", "client2"]
        assert results[8]["loaded"], "the picture was taken before its content was there"
        picture = Image.open(folder / "client1.png").convert("RGB")
        colours = len(picture.getcolors(picture.width * picture.height))
        assert picture.size == (1920, 1080) and colours > 1000, f"the picture has {colours} colours"
        print("the example is right:", colours, "colours in the picture")


def steps(app):
    check(Path(sys.argv[1]) / "bin/renium-headless.exe", "--bundle", sys.argv[2])


if __name__ == "__main__":
    doc = (Path(__file__).parents[4] / "docs/HEADLESS.md").read_text(encoding="utf8")
    assert EMPTY in doc and all(f"    {line}\n" in doc for line in EXAMPLE.splitlines()), "the doc has another example"
    check(Path(sys.argv[1]).resolve() / "bin/renium-headless.exe")
