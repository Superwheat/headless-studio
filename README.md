<div align="center">

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo/rodium-white.svg">
    <img src=".github/assets/logo/rodium-black.svg" width="420" alt="Rodium">
  </picture>
</h1>

**Roblox Studio's own engine without a window. JSON lines and MCP on Windows, Linux, and Apple silicon.**

Real Edit and Play, multiplayer servers, plugins, and on-demand captures. **Up to 4.7× less memory**, **up to 16× less idle CPU**, and **1.8× faster Play** than Roblox's Headless Studio on the same PC.

[Install](#install) · [Quick start](#quick-start) · [Comparison](#vs-robloxs-headless-studio) · [Docs](docs/HEADLESS.md) · [Releases](https://github.com/Superwheat/rodium/releases/latest)

---

<img src=".github/assets/benchmarks/memory.png" width="100%" alt="Memory in MiB on the same Windows 11 PC, Rodium vs Roblox Headless Studio. Empty place: Edit 129 vs 565 MiB (4.4x), Play 365 vs 1,074 MiB (2.9x), Edit after Stop 147 vs 688 MiB (4.7x). 62k-instance game: Edit 281 vs 701 MiB (2.5x), Play 768 vs 1,611 MiB (2.1x), Play + capture 1,500 vs 2,360 MiB (1.6x), Edit after Stop 301 vs 946 MiB (3.1x).">

<img src=".github/assets/benchmarks/speed-and-cpu.png" width="100%" alt="Speed and idle CPU in seconds on the same Windows 11 PC, Rodium vs Roblox Headless Studio. Empty place: Open 2.51 vs 3.97 s (1.6x), Play 1.64 vs 3.02 s (1.8x), Stop 0.02 vs 1.53 s (76x), idle CPU over 20 s 0.16 vs 2.59 s (16.2x). 62k-instance game: Open 2.79 vs 5.84 s (2.1x), Play 2.50 vs 4.39 s (1.8x), first capture 2.33 vs 3.18 s (1.4x), Stop 0.02 vs 2.25 s (112x), idle CPU over 20 s 0.55 vs 4.62 s (8.4x).">

</div>

Measured on the same Windows 11 PC with a GPU, the same Studio settings (graphics level 21) and no plugins: Roblox's early-access Headless Studio (`0.752.400.7521760`) vs Rodium on Studio `0.751.0.7511608`, running the same script (open, wait 10 s, start Play, wait 14 s, two captures 3 s apart, Stop, wait 12 s, then 20 s at rest; empty place played 3 times, 62k-instance game once).

<details>
<summary>All measured numbers</summary>

<br/>

| | Empty place, ours | Empty place, Roblox | 62k-instance game, ours | 62k-instance game, Roblox |
| --- | ---: | ---: | ---: | ---: |
| Open until it answers | **2.51 s** | 3.97 s | **2.79 s** | 5.84 s |
| Memory in Edit | **129 MiB** | 565 MiB | **281 MiB** | 701 MiB |
| Start Play until character spawns | **1.64 s** *(2.60, 1.64, 1.34)* | 3.02 s *(3.02, 3.02, 3.07)* | **2.50 s** | 4.39 s |
| Memory in Play (14 s in) | **365 MiB** *(352, 366, 365)* | 1,074 MiB *(1,069, 1,074, 1,090)* | **768 MiB** | 1,611 MiB |
| First capture | 1.50 s | not measured | **2.33 s** | 3.18 s |
| Second capture | 0.04 s | not measured | **0.06 s** | 0.15 s |
| Memory in Play after capture | 889 MiB | not measured | **1,500 MiB** | 2,360 MiB |
| Stop | **0.02 s** | 1.53 s *(1.52, 1.53, 1.55)* | **0.02 s** | 2.25 s |
| Memory in Edit 12 s after Stop | **153 MiB** *(406, 153, 151)* | 688 MiB *(652, 688, 691)* | **559 MiB** | 956 MiB |
| Memory in Edit at the end | **147 MiB** | 688 MiB | **301 MiB** | 946 MiB |
| CPU time in 20 s at rest | **0.16 s** | 2.59 s | **0.55 s** | 4.62 s |

Memory is total private memory across all processes (including `RobloxCrashHandler.exe`, 24 MiB, for Roblox's). Where three values appear in brackets, the median is shown first (on the empty place, 406 MiB was right after the capture, then 153 and 151 MiB).

Run `python docs/benchmarks/chart.py` to regenerate the charts from the [benchmark data](docs/benchmarks/numbers.json).

</details>

---

## vs Roblox's Headless Studio

| | Rodium | Roblox Headless (early access) |
| --- | --- | --- |
| Platforms | Windows x64, Linux x64 (no X / no GPU), macOS arm64 | No Linux |
| Multiplayer tests | Server + up to 50 clients, each in its own process | Single player |
| Plugins | Local & store (buttons, panels, menus, prompts) | No |
| Viewport & device simulation | Any size (`1920x1080` default), device simulator | Fixed viewport, no device simulator |
| Input | Keyboard, mouse, touch, gamepad, VR controllers | Keyboard, mouse |
| Recordings | Edit & Play, PNG + WAV, over 30 s | Play only, up to 30 s |
| `StudioTestService`, purchase prompts, attribute-only saves | Yes | No |
| Built-in Open Cloud & `list_place` without an API key | Yes | Yes |
| Built-in AI generation (scenes, meshes, textures, materials, animations, characters, procedural models) | Yes | Yes |
| Splitting meshes, rigging your own avatar, animation from video | Yes | Yes |
| Open published place by `placeId` alone / version save notes | Yes | Yes |

Our MCP server also takes Roblox's tool names, among them those for sessions, places, scripts, tests, input and output (`list_roblox_studios`, `open_place`, `execute_luau`, `multi_edit`, `start_stop_play`, …) beside its own (`run`, `play`, `capture`, …).

---

## Install

No prompts, no admin/root rights, checks `SHA256SUMS`, puts `rodium` on `PATH` (run again to update):

**Windows (64-bit):**

```powershell
irm https://github.com/Superwheat/rodium/releases/latest/download/install.ps1 | iex
```

**Linux (x86-64) & macOS (Apple silicon):**

```sh
curl -fsSL https://github.com/Superwheat/rodium/releases/latest/download/install.sh | sh
```

On first use Rodium fetches and prepares Roblox Studio (`0.751.0.7511608`). It keeps both programs up to date. `rbx` 0.8.1 and newer find Rodium automatically.

Already installed? Your copy updates automatically. Your sign-in, scripts and MCP settings keep working. You can also run the installer again to update now.

<details>
<summary>Manual downloads</summary>

<br/>

- [`rodium-windows-x64.zip`](https://github.com/Superwheat/rodium/releases/latest/download/rodium-windows-x64.zip)
- [`rodium-linux-x64.tar.gz`](https://github.com/Superwheat/rodium/releases/latest/download/rodium-linux-x64.tar.gz)
- [`rodium-macos-arm64.tar.gz`](https://github.com/Superwheat/rodium/releases/latest/download/rodium-macos-arm64.tar.gz) (macOS blocks it when a browser loaded it. [What to do](docs/mac.md#installing-it))
- [`SHA256SUMS`](https://github.com/Superwheat/rodium/releases/latest/download/SHA256SUMS)

</details>

---

## Quick start

Sign in to Roblox once, then check that an empty place opens:

```sh
rodium --sign-in
rodium --try
```

Save `<roblox version="4"></roblox>` as `place.rbxlx` and save these requests as `example.jsonl` beside it:

```jsonl
{"id":1,"method":"open","params":{"path":"place.rbxlx"}}
{"id":2,"method":"play","params":{"mode":"server","clients":2}}
{"id":3,"method":"run","params":{"on":"client2","code":"return game.Players.LocalPlayer.Name"}}
{"id":4,"method":"capture","params":{"on":"client1","path":"client1.png"}}
{"id":5,"method":"close"}
```

Run it (`Get-Content example.jsonl | rodium` in PowerShell):

```sh
rodium < example.jsonl
```

- **MCP server:** use `rodium` as both the server name and the command. It uses stdin and stdout. A single-frame `capture` returns the PNG inline.
- **Local port (`rbx` / multiple clients):** `rodium --listen port.json`.
- **Options:** `rodium --help`.

---

## Docs & License

- [Protocol, methods, plugins & recovery](docs/HEADLESS.md) · [Linux](docs/linux.md) · [macOS](docs/mac.md) · [Building & tests](docs/building.md) · [Updates](docs/updates.md)
- Not affiliated with or endorsed by Roblox.
- [GNU Affero General Public License v3.0](LICENSE)
