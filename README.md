<div align="center">

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo/rodium-white.svg">
    <img src=".github/assets/logo/rodium-black.svg" width="220" alt="Rodium">
  </picture>
</h1>

**Roblox Studio's own engine without a window. JSON lines and MCP on Windows, Linux, and Apple silicon.**

Real Edit and Play, multiplayer servers, plugins, and on-demand captures.

In an empty playtest, Rodium used **350 to 366 MiB of RAM**. Roblox Studio used **over 8× as much**.<br/>
Rodium opened **Miner's Haven** (about 62,000 instances) in **2.8 s**. Roblox Headless took **7.01 s** and Roblox Studio **11.91 s**.

[Install](#install) · [Quick start](#quick-start) · [Comparison](#vs-robloxs-headless-studio) · [Docs](docs/HEADLESS.md) · [Releases](https://github.com/Superwheat/rodium/releases/latest)

---

<img src=".github/assets/benchmarks/memory.png" width="100%" alt="RAM in an empty place 14 seconds after spawn. Rodium used 350 to 366 MiB, Roblox Headless 1,064 to 1,126 MiB and Roblox Studio 3,295 to 3,375 MiB with one plugin. The tables below also cover Edit, captures and Miner's Haven.">

<img src=".github/assets/benchmarks/speed-and-cpu.png" width="100%" alt="Miner's Haven opened in 2.8 s with Rodium, 7.01 s with Roblox Headless and 11.91 s with Roblox Studio. In 20 seconds at rest in an empty place they used 0.16, 3.78 and 17.05 seconds of CPU time respectively. Full timings are in the tables below.">

</div>

On 31 December 2026 we tested all three on one Windows 11 PC with the same places and Studio settings. Only Roblox Studio loaded a plugin. Each bar shows a single reading or the high end of a range.

<details>
<summary>Measurements and test setup</summary>

<br/>

| Empty place | Rodium | Roblox Headless | Roblox Studio |
| --- | ---: | ---: | ---: |
| Open (Roblox Studio's second launch) | **2.51 s** | 4.43 s | 8.72 s |
| RAM in Edit (10 s after opening) | **131 MiB** | 561 MiB | 2,608 MiB |
| Play to spawn (repeat starts) | **1.3 s** | 3.14 to 3.34 s | 2.51 to 3.55 s |
| RAM in Play (14 s after spawn) | **350 to 366 MiB** | 1,064 to 1,126 MiB | 3,295 to 3,375 MiB |
| First capture | 1.4 s | 1.43 s | **0.49 s** |
| RAM after first capture | **768 MiB** | 1,620 MiB | 3,300 MiB |
| Second capture | **0.04 s** | 0.11 s | 0.41 s |
| Stop | **0.02 s** | 1.45 to 1.54 s | 1.01 to 1.02 s |
| CPU time in 20 s at rest | **0.16 s** | 3.78 s | 17.05 s |

| Miner's Haven (about 62,000 instances) | Rodium | Roblox Headless | Roblox Studio |
| --- | ---: | ---: | ---: |
| Open until ready | **2.8 s** | 7.01 s | 11.91 s |
| RAM in Edit (10 s after opening) | **284 MiB** | 702 MiB | 3,350 MiB |
| Play to spawn | **2.6 s** | 4.91 s | 4.34 s |
| RAM in Play (14 s after spawn) | **762 MiB** | 1,601 MiB | 4,824 MiB |
| First capture | 2.8 s | 6.29 s | **0.42 s** |
| RAM after first capture | **1,371 MiB** | 2,335 MiB | 4,836 MiB |
| Second capture | **0.05 s** | 0.15 s | Not recorded |
| Stop | **0.02 s** | 2.04 s | Not recorded |
| CPU time in 20 s at rest | **0.55 s** | 4.72 s | Not recorded |

The PC had a Ryzen 9 9950X3D, an RTX 4080 SUPER and 32 GB of RAM. Rodium 5.1.0 and Roblox Studio used Studio `0.751.0.7511608`. Roblox Headless was the early access preview.

RAM is the total private memory of each program and its child processes. We waited 3 s between captures and 12 s after Stop before measuring idle CPU in Edit. Rodium's opening time for the empty place and both of its CPU readings came from a separate run on the same PC with the same settings.

We started Play three times in the empty place and once in Miner's Haven. For the empty place we report how long the character took to spawn on the second and third starts.

Roblox Studio opened the empty place in 20.95 s on its first launch and 8.72 s on its second. Its spawn times cover both launches. Its other readings for the empty place come from the first.

The Miner's Haven test in Roblox Studio ended during the second capture because the PC ran low on memory.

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
