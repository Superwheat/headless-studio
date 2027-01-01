<div align="center">

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/logo/rodium-white.svg">
    <img src=".github/assets/logo/rodium-black.svg" width="220" alt="Rodium">
  </picture>
</h1>

**Roblox Studio's own engine without a window. JSON lines and MCP on Windows, Linux, and Apple silicon.**

Real Edit and Play, multiplayer servers, plugins, and on-demand captures.

An empty playtest uses about **350 MiB of RAM** in Rodium. Roblox Studio uses **over 9× as much**.<br/>
A place with 62,000 instances opens in **2.8 s**. Roblox Headless takes **7 s** and Roblox Studio **12 s**.

[Install](#install) · [Quick start](#quick-start) · [Comparison](#vs-robloxs-headless-studio) · [Docs](docs/HEADLESS.md) · [Releases](https://github.com/Superwheat/rodium/releases/latest)

---

<img src=".github/assets/benchmarks/memory.png" width="100%" alt="RAM in an empty place 14 seconds after spawn: Rodium 350 MiB, Roblox Headless 1,100 MiB, Roblox Studio with one plugin 3,350 MiB. The tables below also cover Edit, captures and a place with 62,000 instances.">

<img src=".github/assets/benchmarks/speed-and-cpu.png" width="100%" alt="A place with 62,000 instances opened in 2.8 s with Rodium, 7 s with Roblox Headless and 12 s with Roblox Studio. In 20 seconds at rest in an empty place they used 0.2, 3.8 and 17 seconds of CPU time. Full timings are in the tables below.">

</div>

On 31 December 2026 we tested all three on one Windows 11 PC with the same places and Studio settings. Only Roblox Studio loaded a plugin. All numbers are rounded. Where we measured more than once, they are averages.

<details>
<summary>Measurements and test setup</summary>

<br/>

| Empty place | Rodium | Roblox Headless | Roblox Studio |
| --- | ---: | ---: | ---: |
| Open (Roblox Studio's second launch) | **2.5 s** | 4.4 s | 8.7 s |
| RAM in Edit (10 s after opening) | **130 MiB** | 550 MiB | 2,600 MiB |
| Play to spawn (repeat starts) | **1.3 s** | 3.2 s | 3 s |
| RAM in Play (14 s after spawn) | **350 MiB** | 1,100 MiB | 3,350 MiB |
| First capture | 1.4 s | 1.4 s | **0.5 s** |
| RAM after first capture | **750 MiB** | 1,600 MiB | 3,300 MiB |
| Second capture | **0.04 s** | 0.1 s | 0.4 s |
| Stop | **0.02 s** | 1.5 s | 1 s |
| CPU time in 20 s at rest | **0.2 s** | 3.8 s | 17 s |

| Place with 62,000 instances | Rodium | Roblox Headless | Roblox Studio |
| --- | ---: | ---: | ---: |
| Open until ready | **2.8 s** | 7 s | 12 s |
| RAM in Edit (10 s after opening) | **280 MiB** | 700 MiB | 3,350 MiB |
| Play to spawn | **2.6 s** | 4.9 s | 4.3 s |
| RAM in Play (14 s after spawn) | **750 MiB** | 1,600 MiB | 4,800 MiB |
| First capture | 2.8 s | 6.3 s | **0.4 s** |
| RAM after first capture | **1,350 MiB** | 2,350 MiB | 4,850 MiB |
| Second capture | **0.05 s** | 0.15 s | Not recorded |
| Stop | **0.02 s** | 2 s | Not recorded |
| CPU time in 20 s at rest | **0.6 s** | 4.7 s | Not recorded |

The PC had a Ryzen 9 9950X3D, an RTX 4080 SUPER and 32 GB of RAM. Rodium 5.1.0 and Roblox Studio used Studio `0.751.0.7511608`. Roblox Headless was the early access preview.

RAM is the total private memory of each program and its child processes. We waited 3 s between captures and 12 s after Stop before measuring idle CPU in Edit. Rodium's opening time for the empty place and both of its CPU readings came from a separate run on the same PC with the same settings.

We started Play three times in the empty place and once in the large one. The time to spawn in the empty place is the average of the second and third starts.

Roblox Studio opened the empty place in 21 s on its first launch and 8.7 s on its second. Its spawn times cover both launches. Its other readings for the empty place come from the first.

The test of the large place in Roblox Studio ended during the second capture because the PC ran low on memory.

Run `python docs/benchmarks/chart.py` to regenerate the charts from the [benchmark data](docs/benchmarks/numbers.json).

</details>

---

## vs Roblox's Headless Studio

| | Rodium | Roblox Headless (early access) |
| --- | --- | --- |
| Platforms | Windows x64, Linux x64 (no X / no GPU), macOS arm64 | No Linux |
| Multiplayer tests | Server + up to 100 clients, each in its own process | Single player |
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
- **Several places:** start one `rodium` process per place. We ran 150 small places in Solo Play at once on a single Linux machine and repeated the test on Windows. [How to do it](docs/HEADLESS.md#several-places-at-once).
- **Several accounts:** `rodium --add-account` signs in another Roblox account beside the first. `rodium --account NAME` works as the one you choose. Each place has its own, so several can work at the same time. [More](docs/HEADLESS.md#several-accounts).
- **Options:** `rodium --help`.

---

## Docs & License

- [Protocol, methods, plugins & recovery](docs/HEADLESS.md) · [Linux](docs/linux.md) · [macOS](docs/mac.md) · [Building & tests](docs/building.md) · [Updates](docs/updates.md)
- Not affiliated with or endorsed by Roblox.
- [GNU Affero General Public License v3.0](LICENSE)
