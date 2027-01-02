# Using Rodium

Open a place in the real engine, run Edit and Play at normal speed with nothing drawn, and draw a
frame only when one is asked for. Engine: 0.751.0.7511608.

**Apple silicon** uses [native Mac Studio](mac.md). It accepts the same
JSON lines and MCP requests for `open`, `run`, `prepare`, `play` (Run, Solo and Server), `wait`, `status`,
`stop`, `save`, `publish`, `teamCreate`, `secrets`, `capture`, `draw`, `adapter`, `finish`, `input`, `look`, `plugins`,
`managePlugin`, `press`, `complete` and `close`. It has its own sign-in.
Installation, automatic updates and audio recording differ on Windows and Linux.

## Use

    rodium [--sign-in [--no-browser]] [--bundle DIR] [--size WxH] [--linger SECONDS] [--trace FILE] [--plugin FILE]... [--no-plugins] [--listen FILE [--idle SECONDS]]

It takes one JSON-RPC 2.0 request per line on stdin and answers on stdout (`"jsonrpc":"2.0"` may be left
out). The same stream is an MCP server, so a script and an agent use one interface. Closing stdin ends
everything it started. Keep reading stdout. If the driver cannot write a complete answer in three
seconds, it exits with an error. The requested operation may already have finished.

The viewport has 1920×1080 pixels, and so has a picture of it, unless `--size` names another size.

Use `rodium` as the MCP server name and command. Roblox's separate `StudioMCP.exe` is omitted from the bundle.
With Studio 0.751.0.7511605 on Windows, that program answered `initialize` but listed no tools while a
headless place was open in a fresh profile.

The same server accepts the tool names of Studio's own server alongside the original
requests. Call `list_roblox_studios` and use the returned `studios[0].id` as `studio_id` on this connection.
Each driver has its own ID and can open one place. `get_studio_state` reports the available
data models. For example, with a place open, call `execute_luau` with `datamodel_type` set
to `Edit` and `code` set to `return game.PlaceId`. `start_stop_play` with `is_start` true
starts a Solo test where `Client` and `Server` are available. Send false to stop.
`get_console_output` reads the last 20,000 bytes of output across requests.
`store_image` takes a local `filePath` to a PNG or JPEG up to 5 MiB. Its `IMAGEID_` reference
lasts until the driver exits.

`search_asset` looks in the user's inventory, the owning group, the current experience
and the Creator Store. Set `scope` to search just one. In Edit, pass a result's
`assetId`, `assetType` and name as `assetName` to `insert_asset`. It inserts at
`parentPath` or Workspace and sandboxes imported scripts. It never buys an asset.
`upload_image` accepts HTTP or HTTPS URLs in `imagePaths`, uploads to the signed-in
user's inventory and returns a map from each URL to its `rbxassetid://` URI.

With a place open in Edit, `generate_mesh` takes a `textPrompt` or a stored `hintImage`
and inserts a textured model in Workspace. `generate_material` puts the generated
variants in MaterialService and returns the first variant's `BaseMaterial` and `Name`.
For example, give it `materialDescription` "Weathered limestone",
`baseMaterial` "Limestone", `materialPattern` "Regular" and `materialId` "Weathered".
If Studio reports "Job polling limit reached", the tool uses Roblox's texture
generator on a square tile instead. This uploads a private mesh and model, uses
texture generation quota and returns one variant with a `textureGenerationId`.
Other errors, including permissions and quota errors, are returned directly.
Use the returned `BaseMaterial` and `Name` as a part's Material and MaterialVariant.
`generate_texture` takes a `textPrompt`, a stored `hintImage` or both. Pass the
`instance_path` of a MeshPart or a Model, or select one in Studio. The tool uploads
the meshes to Roblox and applies the result in place. `model` defaults to `Quality`
for PBR textures. Choose `Fast` for a color map only.
`segment_mesh` splits a MeshPart or a Model containing exactly one MeshPart.
Pass its `instance_path` or select it and supply two to five names in `parts`,
such as `["frame","door"]`. The tool uploads a copy of the mesh to Roblox,
inserts a segmented Model beside the original and returns the new `instance_path`.

`generate_procedural_model` takes a `prompt` and an optional `attachedImageUri` from
`store_image`. For specific parts, set `segmentation` to `explicit` and give `partNames`
such as `"seat,legs,back"`. Edit the resulting ProceduralModel's Size or attributes to
regenerate the parts locally. Its generator runs in Studio's script sandbox.

`generate_scene` runs Roblox's generated layout in Edit and keeps a disabled
`GeneratedLayout` script in Workspace. Give it a `textPrompt`, up to four `images`
(stored image references or base64 image content objects), or both. Optional
`boundingBoxSize` and `boundingBoxPosition` take `x`, `y`, `z` in studs. Set
`useMeshGen` to false for a scene without mesh generation.

`generate_animation` takes a `textPrompt` or the `inputAssetId` of an R6 animation
to convert. An optional `duration` is in seconds, up to 10. The R15 clip goes in
`ServerStorage.RBX_ASSISTANT_ANIMGEN` and, with an `instance_path` to an R15 rig, in
that rig's animation saves. The result includes `clipPath`, Studio's generated
`fbxFilePath` and either `publishedAssetId` or the reason the upload failed in
`publishError`. Studio can leave the FBX in the working directory.

`generate_animation_from_video` takes `"datamodel_type":"Edit"` and an absolute
`video_path` to an MP4, MOV or AVI file up to 100 MiB. Put the recording in a
folder approved for uploads in Studio's MCP Permissions. The clip goes in
`ServerStorage.AnimationSaves`. The result includes `clipPath`, `duration` and
either the `publishedAssetId` URI or `publishError`. External clients ignore `instance_path`.

`generate_avatar` inserts an R15 rig in Workspace from a `textPrompt` or a stored
`attachedImageUri`. Set `avatarName` to name the rig. The default `npc` pipeline
includes clothing, and `modesty` creates a body to dress separately. This can take
more than ten minutes. With `"async":true`, the wait response includes `progress`
from zero to one when Studio reports it.

Rodium enables [animation generation](https://devforum.roblox.com/t/studio-beta-generate-r15-animations-from-a-prompt-plus-optional-r6-motion-rebuilder/4977709)
in its prepared engine without changing the desktop Studio profile.
When the [Prompt-to-Avatar](https://devforum.roblox.com/t/studio-beta-generate-game-characters-with-prompt-to-avatar/4964945)
beta is off or returns `STAGE_FAILED` or `INTERNAL_ERROR`, Rodium uses
Roblox mesh generation and Studio's Avatar Setup.
This uses mesh generation quota, uploads a private character model and returns
`"autoSetup":true`. For a reference image, use a single front-facing character with
the arms away from the torso. If you also supply text or choose `modesty`, this
route asks Roblox for an image preview to apply the changes before making the
mesh. The preview can change facial features, and any clothing it keeps becomes
part of the generated texture.

`auto_setup_avatar` rigs an existing static Model in Workspace and puts the
result beside it. Pass `instance_path` or select one Model. Roblox processes
the model online. `setup_type` defaults to `Platform`. Choose `Development` for
an experience-only character. Use `r15_plus` for advanced R15 or
`non_humanoid_rigging` for other shapes. Omit `classifications` to let Studio
decide. Otherwise give a list of Models or parts, for example
`[{"path":"Accessories.Hat","classification":"Rigid"}]`. Use `Body` for the
body (also the default for unlisted parts), `Layered` for clothing and shoes,
and `EyeLayered` for lashes or brows. For duplicate names, include the
`uniqueId` from `inspect_instance`.

Save advanced R15 rigs (`r15Plus`) as `.rbxl`. Studio can drop the
`HumanoidRigDescription` when it reopens an XML place.

Generation sends the prompt and any reference to Roblox under the signed-in creator's
account. Roblox's permissions and generation quotas apply. By default the call waits
and returns the result. With `"async":true`, pass its `jobId` to `wait_job_finished`
in the same open place. `timeout` counts seconds (45 by default, zero to poll). Call
again while `status` is `Running`. A `Completed` job has its result in `jobResult`,
a `Failed` one has `jobResult.error`. The last 32 finished jobs stay available.

`script_read`, `script_search`, `script_grep`, `multi_edit`, `search_game_tree` and
`inspect_instance` use Studio's dot paths and argument names. `multi_edit` checks all
changes in sequence before writing to the editor. Set `className` to create a script.
Tree searches default to three levels and 200 results. The `text` of a tree or
inspection is JSON. See `tools/list` for the argument shapes and limits.

`user_keyboard_input` and `user_mouse_input` take a list of `actions`. A target such as
`LocalPlayer.PlayerGui.Menu.Start` is resolved at that step, after any earlier waits.
A keyboard action with an `instance_path` clicks the target first. For a plugin panel use
`plugin_gui_id` and the coordinates from `look`. `character_navigation` walks the client
to a part, a model or coordinates along a path computed by Studio.

`list_plugin_guis` gives the `plugin_gui_id` for each open Edit panel. Use that
id with `capture_plugin_gui` to get its PNG, or with the input tools above.
For built-in Studio toggles, find the label in `list_plugin_actions` and pass
the row's four ids to `open_plugin` as `data_model`, `plugin_type`, `plugin_id`
and `item_id`. Set `open` to false to close it. Repeating a state is harmless.

`screen_capture` returns the PNG and echoes `capture_id`. To take a temporary view,
pass both `camera_position` and `look_at_position` as arrays of three coordinates.
In a playtest, call `video_capture` with `datamodel_type` set to `Client` and `is_start`
true, issue input or other commands, then send false to get `artifacts.video`.
The silent AVI contains PNG frames at 15 fps, up to 30 seconds. Keep or delete the
returned files as you would with `capture`.

`http_get` reads Roblox Creator docs and LibMP Markdown or `llms.txt`. A `query`
returns matching lines with `context_lines` on each side, three by default. Set
`return_full` for the whole matching page. `get_best_practices` loads Roblox's
current recommendations once per session, including replacement APIs and guides.
Use `area` for an exact area or `query` to rank by matching words.
`list_roblox_skills` and `get_roblox_skill` (also `list_skills` and `skill`)
list and read the full guides from Studio's Assistant package and enabled personal
skills, even before a place opens. Updating from 5.1.0 prepares the full guides
automatically. If Studio's package has no guides, Rodium supplies
shorter ones. `create_skill` publishes a personal Assistant
skill with `skill_name`, `skill_description` and a Markdown `skill_body`. To edit
one, pass its current `skill_name` and any of `new_name`, `new_description` and
`new_skill_body` to `edit_skill`. Roblox's own guides are read-only.
`submit_feedback` sends the supplied text to Roblox
through Studio. Keep personal data, credentials and project code out of it.

`subagent` takes `subagent_type`, `description`, `task` and optional `context`.
It sends the task, description, any context and selected observations,
including relevant script excerpts, to Roblox TextGenerator. During a test,
`explore` and `playtest` first use the request to choose between Studio's
error log, project inspection and player input. If the choice is invalid,
they ask once more. Only `playtest` can send input. Roblox's quotas apply.
The model can misunderstand a request. Check the answers and test cases.
It has up to twelve steps and cannot publish or call another agent.

* `explore` searches instances, properties, attributes and source in the open place.
* `playtest` can walk, click, type, hold a key for up to ten seconds and
  inspect the running client. It can read the character's position, health and
  movement state and check which game buttons are visible. It stops only a
  test it started itself.
  During a test, both `explore` and `playtest` can report the first server and
  client errors and their stack frames directly from Studio. The record is
  limited to about 4 KiB and resets when the next test starts.
* `screen_capture` describes the viewport using colors and positions from a
  fresh PNG, camera rays and GUI text. The model receives descriptions of
  regions. It may miss small details or misidentify an occluded object.
* `unit_test` in Edit writes a new test ModuleScript to ServerStorage and runs
  it against a project module. The model supplies JSON arguments and expected
  return values for a function. Studio runs the module's own code, which
  can have side effects. The report includes the results and how to rerun them.
  Only use this in places whose code you trust.

**Where it is.** After the [installation](../README.md#install) the command `rodium` works in every new terminal.

| | Program | Studio, settings and logs |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Programs\Rodium` | `%LOCALAPPDATA%\ReniumStudio`, and `%LOCALAPPDATA%\Roblox` as for ordinary Studio |
| Linux | `~/.local/share/rodium` | `~/.local/share/renium-studio` |
| Mac | `~/.rodium` | the same folder |

An unpacked archive also works where it lies. On Windows keep `rodium.exe`, `renium-prep.exe` and
`renium_backend.dll` together. On the Mac its first start installs it in the folder above.

**First run.** `rodium --sign-in` signs you in to Roblox, once ([how](#signing-in-from-a-terminal)). On Windows
that is the sign-in of ordinary Studio: whoever is signed in there can leave this out. `rodium --try` opens a
temporary empty place and exits, which shows whether everything works. Then try the [example](#an-example).
The first start prepares a copy of Studio. On Windows and the Mac it takes the installed one if that fits, otherwise,
and on Linux always, it loads about 600 MB from Roblox.

**Earlier installations.** You can keep your scripts and MCP settings. The previous command
`renium-headless` and the old program paths still work. Running the installer again reuses your
installation, including your sign-in and Studio files.

**Removing it.** Close all sessions and remove the program and data folders above, except `Roblox`.
The previous program folder (`%LOCALAPPDATA%\Programs\Headless Studio`, `~/.local/share/headless-studio`
or `~/.headless-studio`) and the new one can point to the same files. Remove both paths. On Linux and the
Mac also remove `~/.local/bin/rodium` and `~/.local/bin/renium-headless`. On Windows the sign-in belongs
to ordinary Studio and stays.

**A new profile each time.** Studio reads Roblox's experiment settings only when it starts, from the
file its last session left, `AppData/Local/Roblox/ClientSettings/StudioIxpSettings.json` in the
user's profile. In a container or on a build server that begins with an empty profile, a game
therefore runs without them, for example with the older top bar. To test what people see in Studio,
keep that file from an earlier session and put it back before the start. Keep
`AppData/Local/ReniumStudio/account` as well. Roblox sometimes refuses to tell Studio about the account,
and without the last answer in that file a player's `AccountAge` is 0 for the whole session.

It prepares its copy of Studio on first use and after updates. That takes about
a minute, longer when Studio has to be fetched first: `open` waits for it, and its `timeout` counts from
then on. Meanwhile `status` answers `{"preparing":"…"}` with a sentence that says how far it is, which also
goes to stderr. It answers with such a sentence until the engine has signed in, too (on the Mac until the place is there or
Studio waits for a sign-in): before that a fresh one can take its place, and `processes` names only the engine that stays. Rodium also [updates itself](updates.md). The newest build that has opened a place
goes on in place of the one that was started, with the same options, stdin, stdout and exit code; the one that
was started waits for its end. A newer Studio is made ready in the background while a place is open, for the
next start. If preparation failed, the next `open` reports a warning in `output`. If support is partial,
`open` reports it there too and Windows and Linux list the `missing` rules in `status`.
When Roblox refuses the copy, `open` gets a newer one first, also on the Mac, and that can take minutes.

`status.headless` and MCP's `serverInfo.version` give the running Rodium release, or `source`
for an unnumbered build. `status.engine` is the Roblox Studio version. If a newer version of Rodium is
installed, `status.headless_update` gives its version. The next tool reply other than `status` mentions
the update once, with one reminder on the first failure. Look for `update` in the result, a note in
the error message or a separate text block in MCP. Save your work before restarting Rodium.

`--bundle DIR` names a prepared engine instead, whose `WebView2Loader.dll` must be the matching
`renium_backend.dll`. In a test release, the program in `bin` picks the highest four-part version
beside `bin` that has a manifest. Folders ending in `.partial` or `.stale` are skipped even when they
already contain a manifest. An open session keeps using its original engine.

### An example

Start in an empty folder. Save `<roblox version="4"></roblox>` as `place.rbxlx` in plain text.
Save the lines below as `example.jsonl` beside it. They create a floor and a ball in memory,
start a test with two clients, read the ball's height on the server and a client, and save
`client1.png`. The place file stays empty.

    {"id":1,"method":"open","params":{"path":"place.rbxlx"}}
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

In that folder run the first of these commands in Windows PowerShell, or the second in cmd, on Linux and on the Mac:

    Get-Content example.jsonl | rodium
    rodium < example.jsonl

Request 5 returns the player count and the ball’s height on the server. The ball can still
be falling on the second client. Request 6 waits for it there before request 7 reads the
player’s name and the height. These replies came from a Linux run with paths shortened.

    {"result":{"engine":"0.751.0.7511605","place":"C:\\work\\place.rbxlx","unsaved":false,"play":"Stopped","logs":"C:\\work\\Logs","processes":[{"name":"edit","pid":184,"private_mb":163,"working_set_mb":367,"peak_working_set_mb":367,"cpu_ms":5900,"unix_pid":1942376}],"ms":5360},"jsonrpc":"2.0","id":1}
    {"result":{"values":[100],"ms":177},"jsonrpc":"2.0","id":2}
    {"result":{"ms":15294},"jsonrpc":"2.0","id":3}
    {"result":{"ms":37},"jsonrpc":"2.0","id":4}
    {"result":{"values":[2,0.5942386984825134],"ms":8},"jsonrpc":"2.0","id":5}
    {"result":{"ms":38},"jsonrpc":"2.0","id":6}
    {"result":{"values":["Player2",0.59423828125],"ms":54},"jsonrpc":"2.0","id":7}
    {"result":{"engine":"0.751.0.7511605","place":"C:\\work\\place.rbxlx","unsaved":true,"play":"Running(Server { clients: 2 })","logs":"C:\\work\\Logs","processes":[{"name":"edit","pid":184,"private_mb":102,"working_set_mb":312,"peak_working_set_mb":372,"cpu_ms":7780,"unix_pid":1942376},{"name":"server","pid":6540,"private_mb":114,"working_set_mb":346,"peak_working_set_mb":369,"cpu_ms":11320,"unix_pid":1944463},{"name":"client1","pid":4892,"private_mb":260,"working_set_mb":532,"peak_working_set_mb":546,"cpu_ms":13890,"unix_pid":1944687},{"name":"client2","pid":4816,"private_mb":241,"working_set_mb":513,"peak_working_set_mb":513,"cpu_ms":12520,"unix_pid":1944782}],"ms":32},"jsonrpc":"2.0","id":8}
    {"result":{"width":1920,"height":1080,"frames":1,"loaded":true,"engine_ms":1680,"path":"C:\\work\\client1.png","ms":1727},"jsonrpc":"2.0","id":9}
    {"result":{"ms":2558},"jsonrpc":"2.0","id":10}
    {"result":{"ms":292},"jsonrpc":"2.0","id":11}

### Methods

| Method | Does |
|---|---|
| `open`, `save`, `close` | One place at a time. `open` takes a `path`, or the `placeId` of a published place, and answers like `status`. Passing `universeId` as well skips the lookup on Roblox. With its `version` too, an older one of a published place opens, as a copy of its own. A file that is empty, cut off or no place at all is refused before an engine starts. With `changes`, the copy that an earlier session of the place at `path` left with what was not saved, the place opens with those changes, still unsaved, and its file stays as it is until a `save`; another Studio isn't warned before that `save` that the place is open here. `save` with a `path` writes to that file, which is the place's file from then on, and answers with that `place`: a name without a place's ending gets `.rbxl`. A place opened from Roblox has no file, so its first `save` needs the `path`; what is on Roblox stays as it is until `publish`. While Studio writes its own recovery copy, a `save` waits for that; ordinary Studio refuses it then. During a test it saves the place as it is in Edit, without what the test changed. `close` does not save the place. It ends a test first, as the program does when it exits on its own. Studio gives the game about 30 s to finish. Time spent in `PlayerRemoving` can leave less for `BindToClose`. The `close` reply includes any output still waiting, even if the game printed it after `stop` returned. When Studio logs a failed or timed-out close handler, its error appears in the server output. `close` asks Studio to stop the test even when a script won’t yield. |
| `publish` | Sends the open place to Roblox as a new version, as Publish to Roblox does, and answers once Roblox has it. With `"live":false` as Save to Roblox: players keep the version they have. It goes to where the place was opened from, or to the `placeId` and `universeId` given with it, which it replaces; a local file or an older version needs them. A file or a published place that was sent to another one stays open as what it was: `save` and a `publish` without numbers go where it is from, and its changes stay `unsaved` until then. An older version becomes the place it was sent to. An error during a test, and with Roblox's reason when it does not take the place. It has ten minutes unless a `timeout` says otherwise. After a timeout the place may still get there. The next `publish` or `teamCreate` waits for that result within its own timeout. |
| `teamCreate` | Turns Team Create `on` or off for the open published place; Studio then opens it again from Roblox. See Published places below. |
| `secrets` | Outside a test, list or update the open experience's local secrets. Studio shares them on this computer for this account. The test server can use them with `HttpService:GetSecret`. Use `{"set":[{"name":"key","value":"example","domain":"api.example.com"}]}` to add a secret. An existing secret keeps its value or domain if omitted. Use `{"remove":["key"]}` to delete it. Replies contain only names and domains, as in `{"secrets":[{"name":"key","domain":"api.example.com"}]}`. |
| `run` | Luau as in the command bar; returns its values and the output. What JSON has nothing for comes as its text, also in a table: a part's name, `inf`, `\xFF` for a byte that is no letter. Values over 256 MB in all, or with tables more than 124 deep, are refused. `on` picks `server`, `client`, `client2`; without it the player's side in a test, else the edited place. Beside a test with `clients` the edited place answers as `edit`, also to `capture` and `draw`. |
| `prepare` | In Edit, starts reading Studio's scripts and compiling the place's scripts before `play` or a plugin starts a test. If no test starts within ten seconds, the engine releases both the files and the compiled scripts. `mode` defaults to `solo` and can also be `run`. For a plugin's separate server, use `server` with `clients` as described below. |
| `play`, `stop` | `solo`, `run`, or `server` with 1 to 100 `clients` in processes of their own. `run` and `server` wait for the server's `RunService:IsRunning()` to return true. For each client, `play` waits for its player and screen size. If a script ends the test before then, the answer has `"ended":true`. A script that asks for a test right behind a `stop` gets it once the last one is gone. While a script runs the edited place itself (`RunService:Run`), Studio starts no test in it, and `play` with `solo` or `run` is an error that says so. A `play` right after `ExecuteMultiplayerTestAsync` returns waits for that server to close, within the same `timeout`. If scripts hold up a step for ten seconds, `stop` limits them to give `BindToClose` time to run. The server has 30 seconds in all. |
| `wait` | Some `seconds`, or `until` a Luau expression is true. |
| `capture` | A PNG of the viewport at any size, up to 16384 pixels on a side, once Studio has finished loading the view. Check `loaded` before using the picture. While a device is simulated (`StudioDeviceSimulatorService`), it is that device's screen, in its own size, or smaller to fit into the one asked for. Several can run at once, also beside a `draw`: they share its frames, so all have the size of the first, which the answer names. `frames` and `fps` make a recording, `NAME-00000.png` and so on; with `"sound":true` also `NAME.wav`, what this process played from the first picture to the last. The answer names it as `sound`. A file has its name only when it is whole, and its time is when its frame was drawn; that of the sound is when it begins. For another view in Edit set the `Focus` of the camera with its `CFrame`: with the `CFrame` alone Studio turns it back. `linger` is how many seconds to keep the renderer afterwards. It defaults to `--linger`. When a separate server starts, Edit releases its idle renderer. The next picture of Edit starts it again. When a test ends, its renderer stays at most ten more seconds. The first picture of a big game can take seconds. For quick pictures during a test, take one at the start with a `linger` long enough to reach the next one. |
| `draw` | Draws every frame, as for a person, and keeps none: until everything on view is loaded and then for `seconds` (0 if not given), or until `finish`. The answer has `frames`, how many were drawn after it was loaded, and `loaded`. For measuring what a game costs to draw. `linger` as in a `capture`. |
| `accounts` | Lists the accounts that are signed in here. See [Several accounts](#several-accounts). Needs no open place. |
| `adapter` | Says what the engine draws with: `{"name":"NVIDIA GeForce RTX 3060","graphics_card":true}`; `graphics_card` is false where the processor draws, as with llvmpipe or Windows' own. Takes no picture and needs no open place. The query accepts a `timeout` in seconds and defaults to 60. `rodium --adapter` prints the same. |
| `finish` | Ends a recording or a `draw` with one more frame; its own answer then says how many there are. That of a side of a test also ends with the test, and is an error if no picture was taken by then. `on` as in the `capture`, or none for all; `"of":"draw"` or `"of":"capture"` ends only those. |
| `input` | Keys, text, mouse, touch, a gamepad, Studio's simulated controllers and the hands and head of its simulated headset, for the test's client, or for `on`. The first mouse event brings up the game's pointer. After touch, moving the mouse brings it back. With `panel` the events go to a plugin's panel, and with `on` `edit` to the edited place's 3D view, as for a plugin's tool. Studio's panels know no touch, so a finger there is the left mouse button, one at a time. |
| `look` | What a plugin's `panel` shows, or without one the 3D view: what plugins show over it, and in a test the player's screen. `{"shows":[{"class":"TextButton","name":"Go","text":"Connect","at":[331,344],"size":[97,34]}]}` has every text, button and text box in view, with the pixel in its middle; an empty text box has its `placeholder`. Of a letter that a script cut in two there is `�`. What lies on a part or over one in the world is not in it. |
| `plugins`, `press` | The plugins with their buttons and panels, and what uses them; see Plugins below. |
| `managePlugin` | Check or change one store plugin by its Roblox asset number. Changes affect the signed-in account. |
| `complete` | In Edit, asks the active script's editor for suggestions, including those from plugins. Takes an optional `timeout` in seconds. |
| `status` | The place and whether it has unsaved changes, the engine's version, the test, and each process with its number, memory and processor time. Under Wine it also gives its number in Linux, `unix_pid`. `logs` is the folder with Studio's own logs, which goes away with the engine. `reconnects` says that a place with Team Create waits until Roblox answers and it can open again. `ended` says why the last test was ended, when that was for its memory (below). `"stands":{"script":"ServerScriptService.Turns","line":4,"error":"…","on":"server"}` is there while a script of a test stands still, without `error` at a breakpoint and without `on` in a test in one process. |

At `"fps":60` or higher, a viewport recording keeps consecutive Studio frames.
For the recorded view, Rodium carries small timing differences between physics
steps and between render callbacks. If the machine falls behind, the game
still follows elapsed time. The PNG timestamps give the actual drawing times.

To try different scripts in one test, give `prepare` a `testCopy` with the absolute path
of a new empty directory. For ordinary Play, also pass `"mode":"solo"` and wait for
`"soloTestCopy":true` in the result. This selects the next test in the editor's process.
Older engines answer only `"testCopy":true` and expect a separate server. For a separate
server, omit `mode` or pass `"mode":"server"` with the number of `clients` and wait for `"testCopy":true`.

Start the test by `play` or from a plugin. The test has three minutes to supply its
complete `place.rbxl` there. Rename it to `taken.rbxl` within five seconds, change it and
rename the finished file to `ready.rbxl` within 120 seconds. Only the test gets the change.
Removing the directory, creating an `error` file, missing the deadline or a `stop` meanwhile
cancels the test.
Another `prepare` replaces a pending request, or clears it if sent without `testCopy`.

In a server test, `client1`, `client2`, … are assigned in order as the processes start. The players started
by `play` load in parallel and join in that order, so `client2` runs as `Player2`. Each keeps its name until
it leaves. A later arrival gets the next number. Players added together to a running test can join in a
different order. Run `return game.Players.LocalPlayer.Name` on a client to check which player it controls.
`client` means the first one still there.

With `"clients":100`, allow room for 102 Studio processes including the editor and server.
Use `"on":"client100"` to send a command to the last player. StudioTestService takes up to
eight players per call. For more, `play` asks the server to start the rest with `AddPlayers`.
It checks the available memory first. If the estimate for the group is too high, the error
gives the estimate and what's available. The edited place stays open.

If a plugin starts the server itself, send `prepare` with `{"mode":"server","clients":N}` (1 to 100)
immediately before each start, including `testCopy` in the same request if needed. This checks
memory and tells the driver how many players to expect. Windows and Wine can then start loading
them beside the server. The plugin still starts the first `(N-1)%8 + 1` players with
`ExecuteMultiplayerTestAsync` and asks the running server for the rest with `AddPlayers(8)`.
Before adding players to a running test, send the same `prepare` with the new total and
without `testCopy`. This checks the memory needed for the additional players and leaves
the current test alone. Under Wine the estimate includes memory used on the Linux side
and checks the editor's cgroup v2 memory limit when available.

As in Studio, turning on Shift Lock in Solo changes the setting for that process. The next Solo
keeps it. A separate server and its clients start with their own settings.

Network simulation (`NetworkSettings`) stays in Studio's settings after the test and applies on
the next start, just as in ordinary Studio. With simulation on, the server can take about a minute
to notice that a player has left.

In Edit, `run` records a command until it returns or first yields, as in Studio's command bar.
If `run` times out waiting for a result, the code may still run. Check the effect before repeating it.

Headless Edit keeps no undo or redo steps. `SetWaypoint` still succeeds and plugins still receive
recording events. A plugin that starts its own recording can cancel its changes before finishing.
For that Studio takes a snapshot of the place when a recording starts. In a place with 200,000 objects
it took 0.2 to 0.5 s and 300 to 400 MB. Recordings that follow within two seconds use the same one, then it
is released. A check that needs to keep several
steps can call `SetEnabled(false)` then `SetEnabled(true)` on `ChangeHistoryService` before editing,
and `SetEnabled(false)` then `ResetWaypoints()` when done. Only do this in headless Edit.
Disabling the service clears any existing history.

`status.changed_at` is the Unix time in milliseconds of the last edit since opening the place.
It starts at zero even if Studio opens the place with `unsaved` already true. Saving clears
`unsaved` and leaves `changed_at` alone.

On the Mac, `play` normally waits up to 180 seconds for the whole test to start.
On Windows and under Wine, `play` normally waits up to 180 seconds for each step of startup. It waits
for the processes to start, then for each to open the place and answer. While a process opens its
place it has `"loading":true` in `status`. The server can replace a player that dies before
receiving its invitation. If a server or player crashes during startup and there is no replacement,
`play` stops the test and reports which process crashed, its exit code and, when available,
the exception location. A player can still leave by calling
`StudioTestService:LeaveTest()` while the others start.

On all three systems an explicit `timeout` covers the whole start. If it runs out, the test can
still finish starting. Use `stop` to end it.

When `StudioTestService:AddPlayers()` adds a player, you can address it as soon as its
name appears in `status`. Requests wait for that player's place to open. If a `run` times out while the
player is still loading, its code never starts.

When a script starts a test, its client can take several seconds to follow the server.
Requests to either side wait for it on all three systems.

In Solo, `run` reaches one side while the other is captured, so a script can change the server while
the player is filmed. Mac can film both at once. On Windows and Linux they share a view, so input to
the other side and captures of it are refused until the first capture ends. Server mode with one
client gives each a view of its own.

A viewport `capture` waits for Studio's whole content queue on the selected side.
By default the first frame of a picture, recording or `draw` allows 60 seconds without a change in the
number of pending files. While files are arriving it can wait up to 180 seconds in all. Even one pending
file can mean Studio is loading textures or building terrain. With an empty queue the wait can end
earlier if the view stays unfinished for 5 seconds and at least 15 frames. After the first minute,
15 frames with an empty queue suffice. Some games never stop asking for new files, such as a wall of
players' portraits. There the wait ends after 20 seconds in which the queue got no shorter
although several times as many files arrived as it held. The next pictures of that test then wait about
one second. Set `timeout` for a fixed limit in seconds.
Studio keeps fetching the files after the wait ends.
If the wait ends early or the view stays unfinished with an empty queue, the picture comes with `"loaded":false`.
For example, `"loaded":false` can mean a player's clothes are still loading even though the game's UI is
visible. You can wait for that client's queue to empty, then capture again. Check `loaded` on the new
picture too, since drawing can request more files. Studio also removes failed downloads from the queue.
For a test that needs a particular asset, check its `ContentProvider:GetAssetFetchStatus()` as well.

Allow time to draw and save the frame after loading. The driver allows another minute for this.
For example, the first 5120×2880 picture of a place with 223,008 objects under Workspace took
72 seconds on Linux with software rendering. A device can also run out of room for an internal
texture before the requested size reaches 16384 pixels on a side. On Linux with Mesa we saw
this at 7680×4320. A smaller capture can follow on the same open place.

    {"id":9,"method":"wait","params":{"on":"client2","until":"game:GetService('ContentProvider').RequestQueueSize == 0","timeout":30}}

A value of the wrong kind or beyond its limits is refused, and the error says what is taken.

`input` takes `events`, done one after another, a frame apart. Give each action its own event. The engine
checks the events before playing any of them, so an invalid coordinate in a later event cannot leave
a key down. During a test the engine checks each keyboard press and release in the requested
view. A tap on an already held key fails and leaves it down. If focus changes during a hold in the
same request, the remaining events still run and the request reports the interruption.
An input that expires before delivery plays no events. If the error says the input may still take
effect, check what the game received before repeating it.

For Reset Character, press Escape, then R. Before pressing Return, check on the client that
`game:GetService("CoreGui"):FindFirstChild("ResetCharacterButton", true) ~= nil`.
Without the prompt, Return can just resume play. Studio sometimes misses R on the first opening.
If the game allows resetting and the menu stays open without a prompt, close and reopen it
with Escape, then try R again.

Positions are pixels of the viewport, as in
a picture of the size given with `--size`. On a simulated phone they are those of its whole screen, as its
picture shows it in its own size, while `ViewportSize` and `AbsolutePosition` leave out the edge beside the notch.
As in Studio the left mouse button is a finger there, and the others do nothing. A click or the wheel moves the mouse to its place first, a frame
before, so that what lies there is entered and what it was on is left. While a game holds the mouse still,
in first person or with the right button down, it hears how far the mouse moves, and the camera
turns: from one `at` to the next, or `by` so many pixels. Instead of a pixel `at` may be what is written there, or
else its name, as `look` tells it: `{"mouse":"left","at":"Connect"}`. It may take five seconds to appear; if it does
not, or is there in two places, the request fails at that event. Without a `state` a key, button or finger goes down
and up:

    {"id":1,"method":"input","params":{"events":[
      {"mouse":"left","at":[400,288]},                         click; also right and middle
      {"key":"W","state":"down"},{"wait":1},{"key":"W","state":"up"},      hold W for a second
      {"text":"hello"},                                        into the TextBox that has the focus; fails if none has
      {"wheel":-2,"at":[100,400]},{"state":"move","at":[200,400]},
      {"state":"move","by":[300,0]},                           in first person: look to the right
      {"key":"Thumbstick1","at":[0,1]},{"wait":1},{"key":"Thumbstick1"},   the left stick forward for a second
      {"key":"ButtonA"},{"key":"DPadUp"},                      buttons of the gamepad, which is there from its first event
      {"key":"ButtonR2","at":[0.7]},{"wait":1},{"key":"ButtonR2","at":[0]},      pull a trigger by 0.7 for a second
      {"controller":"PS5"},                                    the buttons from here on are a PS5 controller's
      {"touch":1,"state":"down","at":[500,500]},{"touch":1,"state":"move","at":[520,480]},{"touch":1,"state":"up","at":[520,480]}]}}

(on one line, without the notes).

`{"controller":"PS5"}` connects what Studio's Controller Emulator would: `Generic`, `PS4`, `PS5`, `XboxOne`,
`GenericHandheld`, `TVRemote`, or `Quest2` and `Quest3`, a headset with its two controllers. The game gets its button names
and pictures, and a key it lacks is an error. It stays until another one, `{"controller":"none"}` or the test's end.
As in Studio it takes the keyboard meanwhile: W pushes the left stick, and a key it has no use for is an error. For a player
who changes between keyboard and gamepad leave `controller` out: the gamepad of `{"key":"ButtonA"}` leaves the keyboard alone.
A simulated headset takes the keyboard too, and moves with W, A, S, D, Q and E while Shift is held.
With a Quest, or while a headset is the simulated device, `{"part":"RightHand","at":[0.3,-0.5,-1],"turn":[0,90,0]}` moves
the `LeftHand`, the `RightHand` or the `Head`: `at` in studs from the headset's origin, `turn` in degrees, and what
is left out stays.

What was printed since the answer before comes as `output`, a line each: `{"level":"warning","from":"client2","text":"…"}`.
`from` is `edit`, `server` or `client`, in a test with several players the process as in `status`, and `studio` for
what Studio itself says, such as the stack of an error. An answer holds at most 501 lines, as a script can print
without end: the first 250, how many are left out, and the last 250. Of those in between an error stays, as long
as there is room.

`run` returns a JSON array for a table whose keys are consecutive integers starting at 1. Other tables
become objects with text keys. If two keys have the same text, such as `1` and `"1"`, the request
reports an error so neither value is silently lost.

The game itself hears what a `run` prints, but neither its code nor its answer, so a console or an error report of
its own (`LogService`) has only what it would have without them.

A failure is an answer with `error`, and says what the engine printed about it. If the engine itself crashes, the
error says with which number and where, as does every later request until the next `open`; with `--listen` the
program ends, and `FILE` says it. A fault in Studio's own clean-up after a test has closed its place
costs nothing, so only the trace has it.

`unsaved` in `status` follows the changes Studio would save. After a save,
an Edit `run` of `return 41 + 1` leaves it false. Adding a part to Workspace sets it to true.
`open` can already report `unsaved: true` if Studio adds services
missing from the file or converts old lighting settings. Ordinary Studio also asks to save
these changes on close. Restoring the lighting attributes of a current file leaves it clean.

On Windows and Wine, Studio can finish a `save` after its timeout. When that happens,
`status` shows the file Studio wrote. The next `save` waits for the previous one to finish.
On both systems we paused just the engine for 1.35 seconds with a 0.4-second limit on `save`.
The request timed out, and after resuming we could save and verify the edits on disk.
We hibernated a Windows 10 guest for longer than the listener's idle limit. The open connection
still worked and another listener accepted a new one after wake. No place was open in this test.

The bundle's path must be short: Studio does not load scripts whose full path passes 260
characters, and the camera scripts are the longest. A place's path may be longer where its drive has short
names for folders, as Windows' own has; elsewhere it opens with up to 259 characters and saves with up to 245.
On the Mac only the file's name has a limit, 255 characters.

A script that a plugin opens (`ScriptEditorService:OpenScriptDocumentAsync`, `plugin:OpenScript`) is open in Studio's own
editor, which nobody sees: its document, the text and selection in it and `StudioService.ActiveScript` are as in
ordinary Studio. The first one that is opened takes about 95 MB, more of them hardly anything.

Open a script with `ScriptEditorService:OpenScriptDocumentAsync` and place its
caret with `ScriptDocument:RequestSetSelectionAsync`. Call `complete` to run Studio's autocomplete
callbacks there. The result has an `items` array. Each item has a `label`, `kind`, `detail` and an
optional `textEdit`. A plugin can suggest a change across lines, for example to add a `require`
above the current line. To apply it, pass `textEdit.newText` and the four numbers in `textEdit.replace`
to `ScriptDocument:EditTextAsync` on the same document. The numbers are the start line and column and
the end line and column, all starting at 1. Use `textEdit.insert` to keep the end of a word after the caret.

Use `ScriptEditorService:UpdateSourceAsync` to change a script that may be open. Assigning `Source`
directly can leave the open document showing its old text. A later `ScriptDocument:EditTextAsync`
then edits that old text and overwrites the assignment, just as in ordinary Studio.
`UpdateSourceAsync` goes wrong there too, also in ordinary Studio: it can leave the end of the old text
behind the new one, and if the assigned text has more lines than the document, it never returns. When
`ScriptDocument:GetText` differs from `Source`, call `ScriptDocument:CloseAsync` first. That or an edit in
the document also lets a call go on that waits.

To keep a script change from Run or Solo, call `ScriptEditorService:OpenScriptDocumentAsync`
before `UpdateSourceAsync`, then `stop` with `"keepScripts":true`. Studio can discard an update to a
closed script even with that option.

### Signing in from a terminal

When nobody is signed in, `open` fails and says so. If Roblox rejects a saved sign-in, run
`rodium --sign-in` and reopen the place. Studio can renew a sign-in successfully and still
get a 401 when it checks who is signed in. If Studio then needs a new login, Rodium reports the
rejection without restarting Studio. A 401 for a particular place or version alone does not mean this.

Roblox can end the Studio sign-ins on an account's other computers when somebody signs in on a new one.
Each time we saw it, the new sign-in was one with a code. Those through a browser ended none.

On Windows and Linux, if Studio asks to sign in again while a place is open, `status` includes `"signed_out":true`
and the driver reports a warning in `output`. Save your changes to a local file, sign in again and reopen the place.

A local open still needs Roblox to answer. Until it does, `open` tries again every second or two,
within its `timeout` ([without a connection](#without-a-connection-on-a-bad-one-and-behind-a-proxy)).
An open that times out can leave a starting engine running briefly. It waits up to 46 seconds for an in-flight sign-in to finish before exiting.
Forcing it to quit meanwhile loses nothing, see [below](#beside-other-studios-and-when-it-is-killed).

`rodium --sign-in` opens Roblox's own page on your screen, also when an agent has started it. Sign in there as
usual. Rodium notices it, opens a local empty place in a second Studio process to check that the saved session works,
and ends with your name. Nothing is copied and no password is typed in the terminal.

- **On Windows** the page has a window of its own, made with Microsoft's WebView2 (part of Windows 11). It is a
  private one: it does not know who is signed in in your browser and leaves nothing behind. Closing it ends the command.
- **On Linux** the page opens in your browser. At the end the browser asks whether to open Rodium: agree. While Rodium
  waits, it is the first program for links that begin with `roblox-studio-auth:` (`rodium-sign-in.desktop` in
  `~/.config/mimeapps.list`). It passes those for another Studio on, and afterwards the list is as it was.
- **On the [Mac](mac.md)** macOS asks whether Rodium may use `roblox.com` to sign in, and the
  page opens in your browser.

A normal Studio on the same computer keeps its links. On Windows both [share one sign-in](#beside-other-studios-and-when-it-is-killed),
on the Mac and on Linux each has its own.

Where there is no screen, as over SSH, and with `--no-browser`, Windows and Linux offer two ways to sign in from
another device:

- **Near this computer: a code.** Enter it on a device where you are signed in to Roblox, under More > Quick sign in, or
  in a browser at <https://www.roblox.com/crossdevicelogin/ConfirmCode>. A new one is printed when the old one is
  used up. Roblox takes it only from a device nearby. Studio itself has a code on some computers only; on the
  others it comes from Roblox's own page, which needs WebView2 (our Wine has none) and
  opens without a window. Rodium presses the page's button for the code and reads the code, nothing else.
  The address is there at once, the code usually a few seconds later. On a slow computer or connection it can take
  longer, and Rodium keeps trying while it waits. Roblox gives one internet address 10 codes a minute. When they are
  used up, Rodium says so and shows the next one it gets.
- **From anywhere else: an address.** For a rented computer, for example. Open a new tab in any browser, press F12 and
  choose Network, then open the address there and sign in. If the browser asks to open Roblox Studio, cancel. The last
  request named `authorizations` has a response with a link for Studio, `roblox-studio-auth:/?code=…`. Copy it, or the
  whole response, and enter it in the terminal within the minute Roblox gives it. Only the command that printed the
  address can use it, once. The console is no place to look: newer versions of Chrome no longer print the link there.
  Roblox can refuse the link with "Authorization code may not be used from this device", and trying again does not help
  then. It did so twice each for two rented computers (28 December and 2 January), even with a browser from which
  other computers had signed in. Why is not known.

### Several accounts

Any number of Roblox accounts can be signed in at the same time, and each open place works as one of them.

    rodium --add-account       sign in another account beside those that are there
    rodium --accounts          list them
    rodium --account NAME      work as this one, by its name or number

`--add-account` goes like `--sign-in` and signs nobody out. Everything that names no account works as the default,
which is the one you had before. Give `account` to `open`, `open_place` or `list_place`, or start the whole
program with `--account`. An agent can ask `accounts` who is there:

    {"id":1,"method":"accounts"}
    {"id":2,"method":"open","params":{"path":"place.rbxl","account":"MyOtherAccount"}}

Request 1 answers `{"accounts":[{"id":1,"name":"MyAccount","default":true},{"id":2,"name":"MyOtherAccount","default":false}]}`,
and `status` has the `account` of the open place. One `rodium` has one place open. Start it several times to work as
several accounts at once. The server and the players of a test belong to the account of their place, and a place
that opens again by itself keeps it.

When Roblox ends the sign-in of one account, the others go on. The error names the command that signs this one in
again, `rodium --sign-in --account NAME`.

On Windows and Linux these are Studio's own accounts. One that you added in Studio is there too,
and the default is the one that Studio uses now. Switching it there counts for places you open afterwards. Those that are
open stay with theirs. On the Mac, Rodium keeps accounts of its own.

### Plugins

The user's plugins load as in ordinary Studio, from their Plugins folder and from the store, and find the settings they
kept there. A test has them as their files are when it starts. Each `--plugin FILE` takes precedence over a file of
the same name for this session only. The file on disk stays as it was, even in a shared test profile. It can also be
a `.luau` file, which Studio itself does not load, and a second one of the same name gets a number: `Main-2.lua`.
`--no-plugins` leaves the user's own out. They run in Edit and in every test, and each process of a test with a server
and clients has its own. For our own tests, `RENIUM_ISOLATE_DIR` names a folder with plugins
(`Plugins`, `InstalledPlugins`), settings and logs instead, and nothing is uploaded.

In Edit, use `managePlugin` for a plugin the signed-in account owns. An installation or removal
also changes what loads in other Studios signed in to that account. It never buys a plugin.

    {"id":1,"method":"managePlugin","params":{"action":"install","asset":123456}}
    {"id":2,"method":"managePlugin","params":{"action":"status","asset":123456}}
    {"id":3,"method":"managePlugin","params":{"action":"update","asset":123456}}
    {"id":4,"method":"managePlugin","params":{"action":"uninstall","asset":123456}}

Use the number after `cloud_` in a plugin's `id`. The answer gives `asset` and `installed`, and for an
installed plugin its `version`, `enabled` and `autoUpdate`. Use `enable` and `disable` to change whether
it runs, `autoUpdate` and `manualUpdate` to choose whether Studio updates it automatically.
The `update` action asks Studio for the newest version. A change returns an error if Studio still
shows a different state. The answer describes this editor's installed list. Roblox can take longer
to save the change, so check `status` after reopening if you need to confirm it persisted.

The 3D view in Edit uses Studio's own Select, Move, Scale, Rotate, Transform and Pivot tools.
With `on` set to `edit`, a click can select a part and holding W moves the camera.
A plugin can change tools with `SelectRibbonTool`,
take the mouse with `Activate(true)` and return it to the previous tool with `Deactivate()`.

A plugin does its work without a window, and what it would show a person can be seen and used here:

    {"id":1,"method":"plugins"}                                   what there is
    {"id":2,"method":"press","params":{"id":"Tag Window"}}        its button, which opens its panel
    {"id":3,"method":"look","params":{"panel":"Tag Editor"}}      what the panel shows, as text
    {"id":4,"method":"input","params":{"panel":"Tag Editor","events":[{"mouse":"left","at":"Add new tag..."},{"text":"Lava"},{"key":"Return"}]}}
    {"id":5,"method":"capture","params":{"panel":"Tag Editor"}}   and as a picture

`plugins` answers `plugins`, `buttons` (with a plugin's actions) and `panels`, also those that nobody has opened yet.
Each has an `id`, and that or its text, if only one has it, is what `press` and `panel` take. Of a button and a panel with
the same name `press` takes the button. In a test it is about the side on view: the client, or the one `on` named last.
In a test with a server and clients of their own, all of these are about the edited place unless `on` names one of them,
such as `client2`.
A plugin can take a moment to add a button or open a panel, and longer on a busy computer. For 5 seconds after `open`,
`play`, `run`, `input` or `press`, a request that names one waits for it. It waits longer while Studio is still
fetching the user's plugin list or permissions, up to the request's `timeout`. `plugins` lists what is there right now.
Studio has 15 seconds to fetch the list. When Roblox's retry settings are available during preparation,
the bundle adds one retry for a 503 on this read unless Roblox already sets a rule for it. It adds no
retry for a rate limit (429) or a write. If the list still fails, store plugins are missing for that session.
Local plugins still work.
In Solo a panel that starts open on the client can be closed on the server. Pass `"on":"server"` to
`plugins` and `press` to use the server's toolbar. Check `open` before toggling a panel by its `id`.
If a plugin asks for permission before it adds its toolbar, `plugins` already shows the `question`.

`press` presses a button, opens or closes a panel, chooses an item of the menu a plugin shows, and answers what
Studio asks. It answers once the plugin has done what it does at once, with the open `panels`, and with `menu` and `question` if
one of them waits. A disabled button is refused. Pressing or clicking something else closes a menu, as does `play` or `stop`.
An item that opens another menu has that menu's `items`. If a plugin put the same menu in several places, or in itself,
they are in one of them and empty in the others. If a plugin opens a menu over another, `menu` is the upper one, and
the lower one again once that is closed.

- **Questions.** Whether a plugin may use a website or change scripts stays a `question` until one of its `answers` is
  pressed; Studio remembers the answer for the user, as ordinary Studio does. Where Studio lets a person pick an asset, `press` takes its number.
  A request for local file access shows the plugin, the requested access and the reason.
  Use `press` with `Deny`, or with `Allow` and the selected paths in `files`. For directory access give one directory.
  The plugin then works on the real files, and Studio remembers what was allowed for its next sessions.
  A dialog of Studio itself with several buttons is a `question` too. Studio's work stands still behind each of them, so
  one that only tells something is closed at once, and its text is an `error` in the `output`.
- **Files.** `files`, a list of paths for `press`, `input` and `run`, is the answer when a plugin asks which file to open or save.
  Without it the plugin hears that nobody chose one, and a warning says so. If no file dialog opens during
  the request, `output` warns that the supplied files were unused. They expire with the request.
- **Panels.** A floating panel starts at the size Studio gives its contents. On Windows and Linux other panels
  start at 400 by 600 pixels, on the Mac in the room that Studio's window has for them. A panel keeps the `width`
  and `height` you give it in a `capture`. Without them the picture has the size of the panel.
  When a panel closes, a recording of it ends with the frames it has. If no picture was there yet, `capture` is an error.
  Opening a panel on the active side sends `WindowFocused`. Moving the pointer to another panel
  or the 3D view sends `MouseLeave`. Clicking there or closing the panel releases the text box
  you clicked in, so a plugin can apply the change in `FocusLost`.
  To drag with `Plugin:StartDrag`, send a left mouse `down` in the source panel, then `move` and `up` at the destination in a
  second `input`. Name the receiving `panel` or leave it out for the 3D view. The destination decides whether to accept the drop.
- **Saving to Roblox** by a plugin (`SaveSelectedToRoblox`) is a `question` too. `press` with `Save`
  puts the selection on Roblox under its own name, or as `saveAs` says:
  `{"id":"Save","saveAs":{"name":"Oak","description":"a tree","group":123,"asset":456}}`, where `group` makes a group the
  owner and `asset` names one to overwrite. The answer has the new number in `asset`, or Roblox's reason why it takes
  nothing. `Cancel` saves nothing. Avatar items are refused with a warning: Roblox wants its checks and a fee first.
- **A plugin that works long.** Once a plugin has run 10 seconds without a pause, Studio asks whether to stop it.
  That is a `question` with `"running":true`, since the plugin works on until you `press` `Yes`. `No` lets it finish, and
  if it finishes first, the question goes away. Studio does nothing else meanwhile, so a request that times out names the question.
  `stop` ends a test's plugins without asking. A script of the place is ended after 10 seconds, as in Studio. Studio
  goes by the clock. On Windows and Linux, headless counts the time the script really had a processor, for up to
  five minutes, so that other programs on a busy computer don't get a healthy script ended.
  A player of a test with `clients` has no such limit, in Studio neither: a loop without a pause keeps that player from
  everything else until `stop`. `run` with `game:GetService("ScriptContext"):SetTimeout(10)` on that `client`, before
  the loop begins, gives it one.
- **A test that stands still.** With `ScriptDebuggerService` a script can set breakpoints and have tests stop at errors
  (`SetExceptionBreakMode`). Nobody can press Resume here. `status` then says where the test `stands`,
  and what cannot go on meanwhile fails after a second with the same place, line and error. In a test with `clients`
  the other processes take `run` all the same, and on Windows and Linux so does the one that stands still. `stop` ends the test. Nothing stands still any more
  from then on, so `BindToClose` still runs. To let a test go on by itself, set `OnStopped` in it, for example to
  look at `GetStackTrace` there and return `{steppedType = Enum.DebuggerResumeType.Resume}`.

Tried this way, each with its real work: Rojo and Argon (synced from their servers), Roblox's MCP plugin, Tag Editor,
Building Tools by F3X, ResizeAlign, GapFill, MaterialFlip, Redupe, Brushtool, Hoarcekat, Flipbook, UI Labs,
Model Reflect, ExtraScale, GUI Helper, Path Plugin and both Part to Terrain plugins from mkargus and Quenty.
The repeatable tests are in [`plugins.py`](../src/crates/renium-headless/tests/plugins.py).

A plugin compared 73 operations in Edit and on both sides of a test with ordinary Studio 0.751.0.7511605 under Wine.
The window's size and scale and some timings differed. The Solo server creates `PluginManagementService` at startup, so a plugin using
`FindService` can see it earlier than in ordinary Studio.

Rodium keeps Studio's view selector so plugins can find `ViewSelectorScreenGui` in `CoreGui` and replace its controls.
Some other Studio panels are left out. In Edit the comparison found about 20 fewer `FoundationLocalization…` tables
and 20 fewer `FoundationStyleSheets…` folders in `CoreGui`. `ImageLoader`, `LightGuides` and some panel tags in
`CollectionService:GetAllTags()` were absent. A plugin's own objects, its settings and what it finds in the place were the same.

### An engine that outlives the program that started it

With `--listen FILE` the requests come over a port of this computer instead of stdin, from programs that
come and go, several at once if they like. This is the contract with `rbx`:

    rodium --listen C:\path\to\port.json --idle 600 --plugin C:\path\to\Renium.rbxm

- On Linux the launcher starts the listener before the first Studio download. Call `status` for progress.
  As soon as the port is ready, `FILE` holds `{"port":…,"token":"…","pid":…}` and only the user
  who started it can open it. It goes at the end. `pid` is the program that runs, which may be the newest build
  and not the process that was started. If the start fails or the engine dies, the file stays and holds
  `{"error":"one sentence"}` instead.
- A connection to `127.0.0.1` at that port sends the token as its first line, and from then on the same
  requests as above, one a line. Each answer comes on the connection that asked. The engine handles
  requests in order and answers `status` at once. With no test, a `stop` fails and leaves edits alone.
  During a test, `stop` gives another connection's `run`, `wait` or `input` one second
  to finish before it fails with "somebody else stopped the test". A `play` fails at once. If Studio has
  already begun loading the simulation, it may still need to finish starting before it can stop.
  `close` does the same with or without a test, also to an `open`, and the other request fails with "somebody else closed the
  place". A save, a publish or a picture that is under way is finished first. That includes a `save` that ran into its
  time limit. If Studio stays too busy for it for another 20 seconds, `close` says so and where the last recovery copy is.
- If a program ends while its `run`, `wait` or `input` is at work, nobody waits for that any longer than a second
  once another connection asks for something, or once nobody has been connected for `--idle` seconds. What
  the code or the input does goes on.
- Keep reading the replies. Other programs don't wait for a slow reader, but if one takes over a minute to read a
  reply, Studio closes that connection. A request may have finished even if its reply was cut short.
  While a request takes long, the port sends a space every 30 seconds to keep the socket reader from
  timing out, also for one that waits behind another program's. It counts as leading whitespace on the
  next JSON line. The request's own deadline still applies.
- Only a `capture` and a `draw` let others work: the requests of other connections are done while one runs, also a
  `capture` of another process. Its own connection's wait, but for `finish`. In a one-player test the server and the
  client are one process with one picture, so the side that is not captured is refused meanwhile.
- It ends after `close`, also when no place is open, or when nobody has been connected for `--idle` seconds
  (600 if not given). Time asleep does not count towards this limit. A client may close just its
  sending half and read the rest of the replies. At the idle limit during a capture or draw, the driver
  sends a space once a second to check that the client is still there. Changes that
  were not saved at the idle timeout go to a new file beside `FILE`, and `FILE.recovered` holds `{"place":…,"copy":…}`, the place as
  in `status` and the path of the copy. The place's own file is not touched. The same when the engine ends in any other
  way; where it could not save any more, `copy` is Studio's own recovery file and `age` says how many seconds old that was.
  `open` with that `place` as its `path` and that `copy` as its `changes` goes on from there.
  If that folder becomes unwritable, the driver tries the temporary folder instead.
  If neither save works at the idle timeout, it keeps listening while the engine is alive. Reconnect and
  save to a writable folder, or free space and let it retry after another idle interval (at least 30 seconds).
  A Studio that doesn't answer for another two minutes is ended, and `copy` is its last recovery file.
  If it cannot write `FILE.recovered`, it prints the copy's path to standard error. An explicit `close` discards changes.
- The engine and its tests get the environment of the program as it is.

### Several places at once

Start one `rodium` process per place. Send each process its own `open`, `play` and other requests.
With `--listen`, use a different file for each process. Connections to the same port share one place.
Give each process its own paths for pictures and saves.

A prepared engine folder carries the two switches that lift Studio's own limit of 12. How many engines can work
together depends on the computer and on what they do.

On Ubuntu 22.04 under Wine, 150 different small local places reached Edit in 133 seconds. Starting Solo
in all 150 took 52 seconds. Each ran Luau in Edit, on the server and on the client. We checked replication
and a ball falling onto a floor in each game. We asked all 150 for a 640×360 picture at the same time.
Every picture showed the right place number. All 150 stopped, saved to separate files and closed.
We checked the edits in each saved file and that the originals had not changed.

Before we spaced out the starts of the renderers, all 150 picture requests failed. Under Wine, up to
12 drivers now start drawing a view at once. Each gives up its turn at the first frame, even for a long
recording. The wait counts towards the capture deadline. All 150 pictures took 77 seconds together.
The median game clock kept real time before the pictures and ran at 92% of real time during them.

The machine had 122 logical processors, 396 GiB of RAM and a GeForce RTX 4070 Ti SUPER. The engines
used 13.4 GiB in Edit and 44.7 GiB in Play, counting each shared page proportionally. Including the
drivers, consoles and Wine server, that was 14.5 and 45.9 GiB. While playing before the pictures, the
engines used about 45 processors. Larger places or pictures can need more. Check the system limits too.
Together these processes had over 14,000 threads. The Wine server alone had over 150,000 open file descriptors.

We repeated the Linux test at the default 1920×1080. All 150 pictures took 94 seconds together.
The engines alone used 47.5 GiB in Play before the pictures.

On Windows with 64 logical processors and 192 GiB of RAM, the same 150 places passed all the checks.
Opening up to 24 at a time took 33 seconds. Starting up to 30 Solo tests at a time took 40 seconds.
With all 150 games running, we took one 640×360 picture per game in 25 seconds, up to 12 at a time.
During the pictures the median game clock ran at 99% of real time and the slowest at 68%.
The engines and drivers together used 17.2 GiB of private committed memory in Edit and 50.4 GiB
after ten seconds in Play. Before the pictures, the engines used about 43 processors.

All programs of a Windows session stand in one line for every call to its window system, and Studio's main thread
made such calls all the time it was awake: for each wake-up, timer and look for messages. Of 240 engines that got a
command at the same moment, some 140 did not answer within 45 seconds. A headless engine now keeps what it tells its own
main thread to itself and asks Windows for messages from outside every 50 ms while it works (`own-messages`). 240
engines on one Windows with 60 processors and nothing else to do, 28 December:

| | |
|---|---|
| Open, 24 at a time | 6 to 25 s each |
| Each at rest | 128 MB private; all of them together 2 processors |
| One command to all at the same moment, twice | all answered, within 1.5 s and 0.7 s |
| All at work, each a command every 0.4 s | 4,625 commands in 10 s, none failed; half within 18 ms, nine of ten within 110 ms, the longest 3.0 s |
| 30 tests with one player, started together | all began, half within 9.8 s, the last after 15.4 s |
| The pictures of these 30 tests | half within 5.3 s, the last after 8.3 s |

Editors opening together also waited for each other while Qt asked Windows about themes and letter widths.
Rodium uses Qt's built-in style (`QT_STYLE_OVERRIDE=Fusion`) for hidden Windows controls. It keeps Windows'
font measurements, which affect the size of floating panels. Of the first 1,500 requests for a glyph's width,
1,465 repeated a previous one. Qt can now reuse an answer for the same glyph, font and device context within
one clock tick (`fonts`). Studio draws the panels and viewport itself.

On a shared Windows Server with 60 processors, we opened 20 editors together four times. Median times were
11.40 and 10.23 s in the first and last rounds with the earlier build, 5.38 and 6.93 s in the middle two
with both changes. All 80 opened and closed. Other work on the machine varied between rounds.

In a headless multiplayer test, the server and players let hidden Qt widgets inherit the
application style. This saves formatting the command bar at startup. Its script document stays available.
Set `RENIUM_ENGINE_OFF=player-styles` to compare.

Rodium gives the viewport a native window and leaves its parents as Qt widgets. In 38 openings
each way on Windows Server this cut calls to `CreateWindowExW` from 40 to 30 per editor.
Set `RENIUM_ENGINE_OFF=child-windows` to compare.

On a busy Windows disk, checking a bundled camera script took 796 ms during a Run. For later tests in
the same process, headless reuses file attributes for scripts, models and built-in plugins in the prepared
engine. It still checks local plugins, place files and missing files each time.
Set `RENIUM_ENGINE_OFF=asset-info` to compare.

**Under Wine** all engines of one Wine share its server, which has a single processor for itself. While a script or
a plugin has a web request open, as the plugin of `rbx` always has, Studio looked after it 1,000 times a second, and
each look, each window message and each packet between a test's client and its server went through that server. Three or four
tests filled it, and then every engine waited. Requests to it, one player, a web request open, Studio's way with
`RENIUM_ENGINE_OFF=web-wait,loopback,debug-text,in-front,registry-keys` and headless as it is, the same build on 28 December:

| | Studio's way | Rodium |
|---|---|---|
| Open a small place, in all | 60,950 | 35,800 |
| Start a test, in all | 52,100 | 9,600 |
| A test that runs, a second | 9,900 | 80 to 360 |
| At rest after it, a second | 1,030 | 30 to 70 |

- Open web requests are looked after when something comes, a new one is made or one of their timers is due (`web-wait`).
  Each look at them asks the server about five times. So after a dozen looks in a row, longer data gathers for 5 ms between two.
- What a test's client and server in one process send each other stays in memory (`loopback`). Players of a server
  test have processes of their own and use the network as before.
- The log goes to a debugger only while one is there, or a program such as DebugView, looked for once a second (`debug-text`).
- Which window is in front is asked once in each tick of the clock while none is (`in-front`).
- The engine remembers which registry keys it has open and which its own copy lacks, and for two seconds which of the
  computer's settings are not there (`registry-keys`).

With Wine [sharing the registry's font list](linux.md) between programs, two later starts of a small place took 26,962 and
27,089 requests. A brief command in Edit now keeps Studio stepping for 250 ms. If the answer has yet to come
after 100 ms, the driver extends that to the usual 1.5 s and keeps doing so while it waits.

On one Linux machine with 61 processors and 197 GiB of memory, we opened 300 small places under one Wine server,
32 at a time. Each kept a web request open to a local program. For 90 seconds each edited the place about every
three seconds or took a turn in a one-player test, up to 25 tests at once. All 6,837 edits and 69 tests finished.
Each test checked replication, sent input, took a picture and stopped. A command and a status check sent to all
300 at once took at most 0.62 s before the work and 1.22 s afterwards. All stayed signed in and closed cleanly.
Before spacing out starts, opening them all took 318 s, including two initial commands per place. The slowest
start took 149 s. In 4,729 startup traces we found 17 pauses of 120 to 122 seconds between compiling the services
and writing `StudioIxpSettings.json`. All 17 came in four runs of 250 or 300 places before we spaced out starts.
Each reached Edit within a second of that write. The traces do not show what Studio was waiting for.
With `--trace`, look for `web: preparing machine check` and the pair of `web: preparing experiment request`
lines that follow it. These mark when Studio sets up the requests. Compilation runs alongside them and
can finish even after the settings are written.

In another run Roblox answered Studio's machine check with 429 (too many requests) and Studio retried six seconds
later. Under Wine, headless spaces out starts before the first requests go out. It counts drivers waiting to
start and those that started an editor or a separate server in the last 15 seconds. At 20 or more, it schedules
new engines at least a second apart. Closing a place releases its memory reservation at once, but its start
still counts for those 15 seconds while other drivers remain. Play does not wait in this queue. A test counts
while starting and releases its memory reservation once ready. Run and Solo make no new machine check, so
their editor then counts only for the time left from its earlier start. In 16 editors open for more than
15 seconds, Run used to leave 8 GiB reserved and delay the last of 15 new openings by 11 seconds.

With 150 simultaneous opens and an empty queue, the last can spend 130 seconds waiting for its turn.
That counts towards the default `open` timeout of 180 seconds. On Windows and Linux, another connection's
`close` can cancel an open while it waits for its turn or for Roblox's allowance to reset.

In a trial with spacing from the ninth start we opened 300 small places, up to 32 at a time, all signed in and in Edit.
That took 307 s in all. Including the queue, half opened within 32.02 s and the slowest in 39.33 s. No machine
check needed a retry. Other requests, including ones to `users.roblox.com`, still met 429 responses.

On Windows and Linux, drivers in the same session also share how many machine checks Roblox says remain
and when that allowance resets. Each editor needs one check, as does each new server and player. If there
are too few left for the group, the driver waits until the reset and checks again. Another editor can learn of
a later reset during that wait. If it falls beyond the original timeout, the request gets an error explaining
the wait. Run and Solo need no new checks. The shared count lives
only as long as a driver or engine keeps it open. Other computers can use up the allowance in the meantime,
so Studio can still get a 429 and will retry it as usual.

In a virtual machine its network can be the limit. QEMU's own (`-netdev user`) keeps every connection that a program
gives up before it is answered for up to eleven minutes, and one thread looks through all of them for every packet.
With 8,300 of them, after a run with many engines, 30 tests at once took their pictures in 49 s instead of 5.6, some
without all files. It also needs an open file for each connection, and 1,024 are the usual limit; an engine at rest
keeps up to 8. These numbers are from a machine whose network goes through [passt](https://passt.top), which drops such
connections within a minute. QEMU's e1000e card needs its large send offload turned off with it
(`Disable-NetAdapterLso`), or larger files don't get out.

A Roblox service can have just one address. Some new connections to it get no answer, a few in a thousand on a quiet
computer, more than half for a while with 30 engines at work (28 December, on rented computers; whether Roblox or the
way there leaves them out is not known). A request on such a connection waited 21 seconds and more, and one at the
start kept a place closed for 25. Now another try starts beside the first after each second without an answer,
on the Mac after a fifth of a second, 12 at most, and the first one that is answered is used.
No request has another time limit than before. With two of three connections cut off on purpose, four requests of
one engine gave up after 21 seconds before; now none did, and the slowest took 7.2. On the Mac, cut off in the same
way, a place opened in 11 seconds instead of 33 and showed its first picture of a test in 8 instead of 19 (4 and 7 with every
connection answered). Before, a player's name came back as an error in both of two rounds and the name of a place in one;
now all came.

On the Mac this includes `clientsettingscdn.roblox.com` when it has just one address. Studio waits for its
settings before opening a place or starting a local server or player. In ten two-player starts, 13 of the
62 connections to this service took over a second to reach the TLS greeting. With the extra attempts,
one of 62 did. Studio still uses the original address list when DNS returns several addresses.

macOS itself asks for a connection again every second. But there some connections stood within 0.1 s, and then their
first message got no answer for 4 to 12 seconds: 7 of 300 while several engines ran, a third to any server at 20 new
connections a second, none of 430 on a quiet line. Studio waits up to a minute for each. When the question for its first
settings (GUAC) or the one after the sign-in (`validate-machine`) met one, a place opened after 63 and 70 s instead of
3. On the Mac, headless Studio keeps the first connection open and repeats the TLS greeting on a second
connection after 350 ms. It waits one second before trying again, then two, then three and so on. The first
reply wins. The request itself goes out only once. In ten two-player starts on a quiet line, the 956 greeting
replies we timed arrived within 300 ms. When a local test server ignored the first three greetings, the
wait fell from 6.01 to 3.35 seconds.

On Windows and Linux, headless Studio tries another direct IPv4 connection if the TLS greeting goes
unanswered. For startup and sign-in (`apis.roblox.com`, `users.roblox.com`, `auth.roblox.com`,
`clientsettingscdn.roblox.com`), a test's server and players follow the same schedule as on the Mac.
The editor waits one second, then two more, then three and so on. All processes use the editor's schedule
for files and thumbnails (`assetdelivery.roblox.com`, `fts.rbxcdn.com`, `contentdelivery.roblox.com`,
`thumbnails.roblox.com`).
Studio keeps its original connection open while it tries the same address again. Only the greeting is
repeated. Studio sends the HTTP request once and handles any rate limit or slow reply as usual.

A file connection can also go silent later, with up to 64 files asked for on it. Studio waits two
minutes and then asks again on the same connection. On a rented Windows computer this left the first picture
of a big place unfinished after 119 seconds (29 December). Now headless Studio gives such a connection up
once it has waited three seconds without a byte (five on the Mac), and what has no answer yet is asked for again
on a new one. In 113 starts a working connection was quiet for 1.6 seconds at most, also on a slow line and with
the server far away. After the second one given up at a server, and each later one, the next may take twice as long,
for a minute. The server's other connections on which nothing came since go too, with all that nobody waits for. With a connection silenced on purpose the picture was complete after 6 seconds. Before, it was unfinished after 119 there too, and
had used 98 seconds of processor time instead of 27. On the Mac the first picture of a big place, with nothing
downloaded before, took 23 seconds with such a connection, and 131 without this.

An HTTP/3 connection to the file server can also stop answering partway through a transfer. In a place with 62,000 instances
that held up the whole queue for 60 seconds, including requests to other services. The Windows and Linux
bundles use Studio's HTTP/2 fallback from the start (`DFIntHttp3ConnectionRaceLostLimit` set to 0).

### Without a connection, on a bad one and behind a proxy

An open place needs no connection for what is local: editing, saving, Solo, Run, input, pictures and
`close`. For the rest a request waits for the connection instead of failing, and goes out again once the
server can be reached:

| What | Waits |
|---|---|
| `open`, and the server and players of a server test, which each ask Roblox when they start | For its `timeout`. The place is open 2 to 4 s after the connection is back |
| Files, such as pictures, meshes and sounds | For as long as nothing of Roblox's answers. While other servers of its do: 30 s for a server that never answered, ten minutes where a name no longer has an address, else two. A `capture` doesn't wait for files of a server that alone is out of reach for five seconds. It then has `"loaded":false`, and the files still come afterwards |
| What a game asks for: `HttpService`, names, products, groups, thumbnails | 30 s. Then the game gets the error that ordinary Studio gives at once |
| Scripts whose source lies on Roblox (`LinkedSource`, as in old gear) | `open` waits for them as for other files. Each test asks for them anew and Studio starts it only once they are there. It starts without waiting when there is no connection, and they take the source they had last |
| A character's looks | Until 5 s after the connection went, or the player would have no character for that long. Then it has the default ones, as in ordinary Studio. It gets its own about three seconds after Roblox answers again, and is then the same as after a normal join, unless the game has changed it by then |
| `publish`, also when it was cut after it went out, because a second time only makes one more equal version | 30 s |
| What is changed in a Team Create session | On Windows and Linux until the place is open again, see [Published places](#published-places). On the Mac what was changed without a connection stays only in the copy |
| Anything else that changes something and was cut after it went out | Not at all. Roblox or the game's own server may have done it already, so the error comes at once, as in ordinary Studio |

After five seconds `output` says so once for each process of Studio: `No connection to assetdelivery.roblox.com
for 5 s. What was asked for goes on once it is back.`, and later `The connection is back after 41 s.` or
`tr.rbxcdn.com is still out of reach after 38 s. Studio goes on without its files.`
Ordinary Studio waits for a line that is silent, but tries only once more, within two seconds, where the computer says
that there is none. 15 s of that while a place loaded left 19 % of its picture wrong for as long as it was open.
Now the same picture is complete about two seconds after the connection is back, and equal to that on a good
one. The same holds for 46 s without a connection in a test. To compare, set `RENIUM_ENGINE_OFF=broken-line` on
Windows or Linux.

A connection can also end without anybody saying so, when a VPN goes on or off or a router starts anew. Studio
then waited for minutes. Now what nobody confirms for about ten seconds counts as lost, and its requests go out
again on a new connection. Proxies and some VPNs confirm everything themselves. So ten seconds without a byte are enough
as well for a server of Roblox's, if everything asked of it at that moment only reads (three seconds for files,
five on the Mac, and there 30 while a `publish` is on its way). A proxy that
has not answered after ten seconds when it was asked for a way to any server is asked again. Somebody else's server and
a `publish` may take long, so on Windows and Linux that server is asked after 10 and 20 seconds whether it is still there, a
question that is part of HTTP/2. While it answers, Studio waits as long as it always would. Without a word for ten more
seconds the `publish`, or what a game only reads, goes out again. What is on its way gets its time as well, at least a second for
each 16 KB, because Roblox says nothing while a big place comes in. What else changes something waits for
Studio's own limit. The connections to `auth.roblox.com` and
`www.roblox.com` are left as they are, and [renewing the sign-in](#beside-other-studios-and-when-it-is-killed) has its own way.

Studio gives some answers only three seconds, such as whether the account may open the place, and `open` failed when
one of these hit a connection that had died. Now each answer of Roblox's has 20 s, and what found no connection in time
goes out again. With every connection dead 0.8 s after an `open` began, the place is open after 13 s, and a `publish`
that lost its connection on the way is done after 32.

Sometimes Roblox itself can't answer and says so, with a status of 500 to 599. Studio asks most things once more,
after about three seconds, and some never: one such answer about whether the account may open it, and a published place didn't
open. With two in a row it had no plugins from the store, a player had the default looks and a game got errors. Now what
only asks, and a `publish`, goes out again after half a second, one, two and four. Studio gets the last answer, and
if that is still such a one, `output` says it: `apis.roblox.com answered 503 to all of 5 tries in 7 s. What was asked for
is missing.` For the next minute the same question goes out only as often as Studio asks it. What a game's own server
answers goes to the game as it comes.

On a slow connection a file may take ten minutes instead of one, as long as something arrives each minute. On
Windows and Linux a `publish`, which Studio ends after two minutes, may take an hour if its `timeout` allows it, as
long as something of it gets through every five. We
tried 250 KB/s, a server 300 ms away and 8 % of all packets lost: everything came, only later. `close` can take
up to ten seconds there, because Studio first sends what it still has to report.

Studio loads all files of a server over one connection, and each lost packet slows that one down. Once several are
on their way and one takes longer than two seconds, they come over up to 32. With 2 % of all packets lost and
60 ms there and back, 16 sounds of together 38 MB came in half a minute, on the Mac too. Before, they had not
come after three minutes. A single big file still has one connection. To compare, set
`RENIUM_ENGINE_OFF=file-connections` on Windows or Linux.

**A proxy.** Rodium uses the one in `HTTPS_PROXY` or `ALL_PROXY`, `http://` or `socks5h://`, with
`NO_PROXY` for the exceptions, and `NAME:PASSWORD@` before its address when it asks for them (Basic). On Windows
and the Mac it also takes the one from the system's settings, with a setup script (PAC) too, when Roblox cannot
be reached without it. On Windows that can be one that only the network announces (WPAD). Rodium looks for it once
Roblox does not answer, unless the settings forbid it, and starts Studio again with it.
Ordinary Studio knows only the variables, and no password. When the proxy refuses, `open` says what it
answered. The way is chosen when an engine starts, so after switching a proxy on or off open the place again.
A VPN needs no setting.

Some proxies and filters open the connections and answer with a certificate of their own. Studio trusts only the
certificates that come with it, not those of the system, so `open` and `--sign-in` fail there within seconds and say so.
`SSL_CERT_FILE` can name a file with all the certificates to trust, as other programs take it. On Linux that is the
system's own, `/etc/ssl/certs/ca-certificates.crt` or `/etc/pki/tls/certs/ca-bundle.crt`. On the Mac this makes one:

```sh
security find-certificate -a -p /System/Library/Keychains/SystemRootCertificates.keychain /Library/Keychains/System.keychain > ~/roots.pem
export SSL_CERT_FILE=~/roots.pem
```

On Windows PowerShell does:

```powershell
Get-ChildItem Cert:\LocalMachine\Root, Cert:\CurrentUser\Root | ForEach-Object {
  "-----BEGIN CERTIFICATE-----`n" + [Convert]::ToBase64String($_.RawData, 'InsertLineBreaks') + "`n-----END CERTIFICATE-----"
} | Set-Content -Encoding ascii "$HOME\roots.pem"
$env:SSL_CERT_FILE = "$HOME\roots.pem"
```

Not possible: a proxy that wants a Windows login (NTLM, Kerberos), and the live connections of Team Create through a
proxy, as they use UDP.

**The first download of Studio** goes on where it stopped when the connection is back, for up to ten
minutes without a byte, and says that it waits. After that, or by starting headless again, nothing is loaded twice.

### Studio's boxes

Nobody can answer a box here, so every one is answered at once and none waits. Its text comes with the
next answer's output as a warning; if the engine ends with it, it is the error.

| Box | Answer |
|---|---|
| The computer is short of memory for one more Studio, asked at the start | Continue, without a word |
| A message from Roblox at the start, such as that this Studio is too old | OK; if the message ends Studio, `open` fails with its text |
| The place's lighting is brought up to date | closed; the place opens with the new lighting, as in Studio |
| The file is in use by another program, or read-only | OK; it opens, but `save` needs another `path` |
| Low on memory, while it runs (Restart or Continue) | closed, which goes on; nothing is lost by a restart |
| Aerodynamic meshes are being computed | closed; the work goes on |
| Saving failed | OK; `save` fails with the reason |
| Keep script changes made during Play | `stop` with `"keepScripts":true` answers Yes. By default it answers No and warns that it discarded the changes. If Studio is set to Always Save, it keeps them without asking |
| A command that has run for 10 seconds without a pause | Yes: Studio ends it, but not on a player of a test with `clients`. On the Mac it can go on as long as its `run` waits. About a plugin you are asked, and about a busy computer, see above |
| Any other box | its default button, as Enter would press; without one it is closed, as Escape would |
| Any other dialog, and Windows' own message boxes | closed, never agreed to |

### Open Cloud through Studio

Open a published place, then use `get_permissions` to check the experience's MCP permissions.
An optional `experience_id` selects another experience by universe id. With no place open
or id specified, both reading and requesting changes apply to the user's defaults.

When `requests_enabled` and `elicitation_supported` are true, an MCP client can ask the
user to approve a change with `request_permission_change`. Pass a `reason` and a permission
key or Open Cloud scope in `permission` with `allowed` set to true or false. To ask for
several changes together, send these pairs in `changes`. An optional `http_domains` array
replaces the full list of HTTP domains. An empty array clears it. Studio keeps the other
permissions and saves a change only after the user accepts the client's approval form.
If requests are disabled, the user can enable them on Studio's Start Page under
Background agents > Permissions. Never repeat a request the user declined.

For example, replace 123 with the open experience's universe id and pass the required scopes.

    {"id":2,"method":"get_permissions"}
    {"id":3,"method":"open_cloud_invoke","params":{"method":"GET","endpoint":"/cloud/v2/universes/123","scopes":["universe:read"]}}

Studio authorizes the call. Supply no API key or headers. The endpoint is a path under
`https://apis.roblox.com` including its query string. For POST, PUT or PATCH, `body` is a
JSON string. With `bodyEncoding` set to `multipart`, it holds a JSON object of form fields.
Pass up to five assets in `files`, each with a field `name`, an absolute `path` and an optional
`contentType`. This selects multipart automatically. The user approves upload folders in Studio.
Writes affect live data. The result includes `statusCode`, `success`, and `body`.
Use pagination when `truncated` is true. If Studio lacks MCP permissions or denies a scope,
the request fails without trying another way to sign it.

### Published places

`list_place` asks the signed-in Studio for the same lists as its start page. No key is needed.
When no place is open the engine closes after the reply. Give `source` one of these values.

| Source | Results |
|---|---|
| `recent`, `local` | Recently opened Roblox places or local files |
| `mine`, `shared` | Experiences you own or that others shared with you |
| `groups`, `group` | Groups you can create in, or experiences of the given `group_id` |
| `templates` | Templates for new unpublished places |
| `universe_places` | Every place in the experience with the given `universe_id` |

Use `query` to filter names. The first page has `page_index` 0. The default `page_size` is 25,
with up to 100 per page. Each reply includes `results`, `total` and `has_more`.
Pass a result's `place_id` or absolute `file_path` to `open_place`. It checks an optional
`universe_id` against Roblox. Opening a template gives an unpublished copy with a `templateId`
in `status`. Use `save` with a file path for that copy. `close_place` keeps the driver available
for another place. It refuses to discard edits unless you pass `discard_unsaved_changes` as true.
Team Create keeps changes as usual.

`save_place` saves to the open file or makes a Roblox version without publishing to players.
For a version history title, pass `notes` only when asked. With no edits a title can replace the
latest version's notes. For example, after opening a place from Roblox, send

    {"id":2,"method":"save_place","params":{"notes":"Before the lighting changes"}}

Check `status` for `Saved`, `NotNeeded`, `NeedsUserAction`, `Busy` or `Failed`. A successful
Roblox save returns its `version`. If `notesSaved` is false, read `notesError` before doing
anything else. Saving again might create another version. Studio shortens long titles
(`notesTruncated`) and checks the text before saving. Local files have no version history.
Use `save` with a path to save a file copy, including for a template or an older version.

**Versions.** Each `publish` makes a version. `open` with a `version` gives that one as a copy that belongs to no place
yet; `publish` with the numbers of the place brings it back as the newest. A version that does not exist is an error.
A copy that goes to its place gets the experience's avatar rules from Studio. On Windows and Linux they come after the
copy was sent, so `unsaved` is true again. On the Mac it stays false. Studio makes them anew each time it opens the place.

**While it publishes.** Studio copies the place a moment after `publish` was asked for. A change made until then goes
along and counts as saved; a later one stays unsaved. If the publish fails, everything stays unsaved.

**Team Create.** A published place with Team Create opens as a session with everybody who edits it, and `status` has
`"teamCreate":true`. Each change goes to Roblox and to the others at once, so `unsaved` stays false. An account can be
in such a session once: when it opens the place a second time, also in ordinary Studio, the first editor is out.
Studio leaves it standing with a notice; headless ends it then, and the error says `Team Create ended for this editor`
and why. If the place changed since its last version, headless keeps the copy that Studio makes at that moment, named
in the error and in `FILE.recovered`. Open the place again to go on. An editor at rest looks twice a second for what
the others change. A test in a session runs on a copy of the place, as in ordinary Studio.
`save` needs a `path` there and writes a copy of the place as it is in this editor. Its answer names that file as `place`.
The place that is open stays the one on Roblox, and the session goes on.

Roblox also ends the session of an editor that it hasn't heard for a minute, and ordinary Studio then opens the place
again without what was changed in that minute. On Windows and Linux headless ends such a session itself after 55 s of
silence and keeps those changes. It opens the place again once Roblox answers, but no sooner than 105 s after the cut,
because Roblox holds the old session until then and would end the new one with it. It puts the changes in and says so in
`output`, which takes about five seconds: new, moved and removed objects, properties, attributes, tags and scripts. Where
somebody else changed the same property meanwhile, yours counts. Until then `status` has `"reconnects"` with a sentence
and `"unsaved":true` if something waits, and other requests wait too, for as long as their `timeout` allows. What can't be
put in, `output` names, with the path of a copy of the whole place from then. That is anything on an object that
somebody else has removed, and voxel terrain, of which only a different number of cells is noticed. A test ends with its
session. `close` waits for Roblox within its `timeout`. After that it answers with an error that names the copy, which is
also in `FILE.recovered`. After a shorter silence the session just goes on.

Team Create belongs to the whole experience. When somebody switches it off in one of its places, the sessions in its
other places end too, and Roblox makes no version of them: the place there lacks what was changed since the last one.
Ordinary Studio then has these changes only in the local copy that its window offers, and headless only in its own
copy. So after `Team Create ended for this editor`, compare the copy with the place before you go on.

When the last editor leaves Team Create, Roblox can add a version even if nobody edited the place. If you only
looked, headless closes without requesting a save or waiting for the next version.

For about 15 s after a session began, Roblox often starts the next session with the previous version. Sometimes it
still does so a minute later. Such a session lacks the last changes, and when it ends, its state becomes the newest
version. The changes are then only in the place's version history. Here `close`, and the end of the program, first save
what changed as a version and return no sooner than 20 s after the session began. The same wait applies if you saved
a version, published or switched off Team Create in that session. If Studio cannot confirm the save, the editor still
closes and `close` returns the error. Opening the place again immediately can then lose changes.
Switching Team Create off opens the last version too, so what changed is saved first. Switching it on within 20 s of the
start of the last session waits for the rest of them.
Roblox can switch it off without ending a session that has only just begun, and ordinary Studio then stays in that
session. On Windows and Linux headless notices this after some 8 s and opens the place again itself.
Rodium compares the version that a new session began with to the version history. If the session lacks
the newest one, and only you can edit the place, it leaves the session, restores that version, waits and joins again. That takes
about 40 s, and the output tells of it; the published version stays the same. If this cannot work within the time that
`open` has, the error names the version to restore. In a place of a group, or one that somebody else has the right to
edit, it changes nothing and only says which version may be missing, since somebody could already be at work in it. On
the Mac, `open` always only says it.

**Tried** in one private place with Studio 0.751.0.7511605 under Wine and on the Mac: saving and publishing (2 to 3 s),
a local file sent to the place, opening and restoring versions, switching Team Create on and off, an edit, a Solo test and
publishing in a session, opening it again, the same account coming in a second time, and publishing with the connection cut.
A session with a second account was not tried.

**Data stores.** With Studio API access enabled on a private test experience, games under Wine wrote synthetic
profiles and scores to Roblox. Fresh games in ordinary Studio and headless loaded all five profiles and four scores.
Run had no player. The player tests saved once on leaving and once in `BindToClose`, even when another close
handler raised an error. This included closing Solo directly and a separate player leaving before the server stopped.
In another Solo test, a second Play timed out during shutdown. Closing then still let the first game save after 17 s.
We removed the test entries and their versions and switched Studio API access back off.

On Windows and under Wine we killed the driver during Solo and during a server test. We also triggered the
low-memory stop in a server test. In all three cases a fresh session read back one write from `PlayerRemoving`
and one from `BindToClose` at Roblox. This needs the Studio processes to stay alive while the game saves.

A published game can also save only in `PlayerRemoving`. In Solo and with a separate server on Windows,
under Wine and on the Mac we first opened the store 28 s into that handler. The next Play read the write
at Roblox before the editor closed. On all three systems a short write in a separate server took 1 to 2 s to stop.

If a game queues saves for a background loop, wait for that queue to drain in `BindToClose`. The server can
close before the loop runs again once the handlers have returned. If Studio cannot tell which handlers
are still running, Stop can take about 29 s. A script error, a failed request, Studio's own time limit or
a forced exit of Studio itself can still lose a save.

## When an engine takes too much

An engine as large as its place makes it is left alone, however full the computer is. One that grows without end, through
a game's script, a plugin or a fault of ours, is ended before it takes the computer along. Two things have to be true:

- Less than a sixteenth of the computer's memory is free (2 GB of 32, never more than 4). With less Windows begins to use
  its pagefile: measured on Windows 10 with 32 GB at 1.4 GB, with 8 GB at 0.4 to 0.7.
- One of the engine's processes holds more than 3.5 GB, and more than three times what its place needs. That is what it took
  once it was open, or 5.5 KB for each of its instances when somebody has filled it since. Where three times that is more
  than half of the computer's memory, that half counts, but never less than the place itself. While the place opens it
  is a quarter of the memory. In tests with more than eight clients, the processes count together
  because they can fill the computer even when each one is small.

Then the test ends first, and the edited place stays as it is; `status` has the reason as `ended`, and a request at work gets
it as its error. If that does not help, or no test runs, the engine ends. Its unsaved changes go to a new file, which the
error names: in the folder of `--listen`'s `FILE`, else in the temporary one. If the engine answers nothing within 5 seconds they
cannot be saved; with `--plugin` Studio's last recovery file is kept then.

Of several engines the one that holds most is the first, and the others wait up to 15 seconds for what that brings. Each looks
four to five times a second. Between two looks Windows itself refuses a process what would leave less than a thirty-second part of the
memory free: a script then gets the error `not enough memory`, and an engine that cannot go on without it ends. Wine has no such
limit. Studio refuses a script more than about 4 GB in any case.

On the Mac the first of the two things is macOS's own warning that memory runs short. macOS keeps about a third of its
memory for files and compresses the rest before it writes any to the disk, so what is free never gets small. The warning comes when
compressed memory takes half, and that is before macOS begins to write any of it to the disk. The second is the same. Between two looks
nothing holds a process back.

Measured on Windows 10 with 8 GB of memory, against a process that took 1 GB a second: the engine ended after 8.8 seconds at
5.8 GB, 0.3 GB of the computer's stayed free at the least, its pagefile grew by 70 MB, and an engine beside it answered as before.
With Studio's own engine on Windows Server with 10 GB: ended after 14.9 seconds at 7.2 GB, with its unsaved changes in a file.
Without this rule 10 GB were given in 30 seconds, nothing stayed free, and the engine beside it was pushed out of memory.

**The disk.** A script that prints 300 lines in every frame writes 5 GB an hour into the engine's log. An engine whose log is
larger than what is left on that disk, or than 10 GB, ends in the same way (from 1 GB on). The log goes with the engine; when
`rodium` itself was killed, the next one that starts takes it away.

**The processors.** A game can keep all of them busy without end. While an engine and its test take more than half of the
processors, looked at every ten seconds, they run at a lower priority, and other programs come first. Measured on Windows 10 with
8 processors all busy: a program that draws 60 pictures a second is 40 to 170 ms late beside work of the same priority, and not late
at all beside work of the lower one. On Windows Server with 8 processors, beside a real test in Studio's engine that is as heavy as
it can be, 5 of 100 pictures were 22 ms late or more without the rule and 1 ms with it, and the game was as fast (0.44 to 0.45
seconds a second). Otherwise the engine keeps its normal priority, because with the lower one it would stand still beside a program
that takes every processor, such as a compiler. Two heavy tests at once take less than half each, so the rule does nothing for them:
5 of 100 pictures are 35 ms late or more.

On Windows the driver lowers only processes at normal priority and restores only those it lowered.
If you change a process's priority with `rbx pf`, the driver leaves that change in place.

On the Mac, the driver switches its own Studio processes to background priority while they exceed
the same limit. macOS can also slow disk access and new network connections during that time.
The driver leaves an existing background setting in place.

On Windows, if a 50 ms wait takes at least 150 ms while a test starts, the editor can run above normal priority
for short turns of about 5 ms. It counts CPU time across all its threads and skips turns when it already gets a
quarter of one processor. This ends when Studio finishes starting the test or after 26 seconds. It applies only to
the editor at normal priority. It does not boost Wine, the server or the players.
Set `RENIUM_ENGINE_OFF=startup` to compare.

On Linux, after more than eight clients have joined, the packaged launcher distributes them over
the processors already available to the test. On machines with at least four logical processors it
leaves a fifth (at most 16) free of clients so that the server can keep up. It leaves the server
unrestricted within the original set and skips threads that already have a different assignment.
This changes no process priorities. Other programs can still use all their processors.

On Windows the driver distributes clients only when there are more than eight and they
outnumber the available logical processors. It leaves the first fifth free of clients and
assigns each client one of the others. While taking pictures a client can use the whole
client pool. The driver skips machines with multiple processor groups, tests with fewer
than four available processors and clients with a different affinity mask.

## Beside other Studios, and when it is killed

**Two at once, with one sign-in.** Two were started in the same instant, a third while they ran. All three
were signed in to the same account and stayed so; two server tests started in the same moment each ran
their own place, with their own client. Two things are shared, and both are taken care of:

- The saved sign-in. It lasts 15 minutes, and renewing it ends the one before. While it has more than two minutes
  left, every start and every engine of a test takes it as it is, all at the same time. With less, they take turns
  through a named mutex that all engines of Rodium share: the first renews it, and the others go on at once.
  Roblox takes one renewal per account at a time. When another computer with the same account renews in that moment,
  headless is refused and tries again some seconds later.
  An engine that ends in the middle of a renewal loses nothing either, on Windows and Linux.
  Roblox takes each saved sign-in for one renewal and ends all of them when a used one comes again.
  An engine that was killed between its question and the saving therefore signed everybody out: 2 of 5 were lost in
  our trial with a made-up Roblox. Now a short process of its own asks, which goes on when the engine and the driver
  end. It saves the new sign-in where Studio keeps it and leaves the last four answers for each account, encrypted for the user, in
  `%USERPROFILE%\AppData\Local\ReniumStudio\sign-in`. Who comes with a used sign-in gets the answer from there. In the
  same trial 14 killed drivers and engines, eight at once with four of them killed, and a Wine that ended before it
  wrote its registry lost none.
  A bad connection loses it only where Roblox took the question and its answer never arrives: the next sign-in was in
  it, nobody can ask for it again, and `open` says that Roblox ended the sign-in. Nothing is asked before a connection
  is there, and one that stays silent is given up after 3 to 6 s, on Windows after twice that. No question goes out
  later than 17 s after that process began. Once it is out, the answer may take two minutes, also when Studio has given
  up. In the trial answers after 5 to 100 s, a question that got lost, and 8 to 40 s without any connection all kept
  the sign-in, on Linux and on Windows. So did a way out that only Studio knows, such as `all_proxy=socks5h://`.
  Before, Studio asked by itself after ten seconds without a connection and waited for less than ten more, so a slow
  answer then signed everybody out. Other Studios on the computer wait up to 25 s for a renewal that is under way, and
  try again after that. Four that started during one that took 100 s were all open after 112 s.
  Each account has a sign-in and a turn of its own, so none waits for the login of another. Only the renewal itself, one question
  to Roblox, goes one at a time on a computer, as in ordinary Studio.
- `%LOCALAPPDATA%\Roblox\server.rbxl`, where Studio puts the place of every server test. Two tests that
  started together stopped at its lock. Now each engine has a file of its own, `server1.rbxl` and so on.

**A desktop nobody sees.** On Windows the engine and its tests have a desktop of their own, in the window station
without a screen that Windows gives every sign-in for hidden programs. Beside the visible desktop it would leave a
trace: Windows never tells its compositor (`dwm.exe`) that a desktop there was closed. The compositor keeps each one,
about 10 KB, until the user signs out, and goes through all of them for every picture on the screen. After 21,700
opened places it kept two processors busy without a pause and no program could open a window any more. 200 desktops
made in the other station left nothing behind. Where Windows refuses that station, the desktop is made as before.

**Beside a normal Studio.** Read in the engine's code, not run. While both run, they renew the sign-in under a
mutex of Studio's own; the one that has to wait takes the new one from the other. Rodium can not sign
anybody out: its sign-out does nothing, and the saved sign-in can not be deleted by it. A normal Studio in which rbx
works takes the same turns as headless.
When another Studio renews at the same time, Rodium can retry a refused renewal once.
If Roblox rejects the saved user and Studio asks for a new sign-in, Rodium reports it right away.

**Losing the connection.** The open place stays usable, see
[without a connection](#without-a-connection-on-a-bad-one-and-behind-a-proxy). Keep a local copy, since nothing can be
published meanwhile.

**One place opened twice.** The second one opens it read-only, as Studio does, and says so in its output. Its
`save` is an error; `save` with another `path` works.

**Another program changed the file.** `save` checks the open file's identity,
length and last write time against the last open or successful save. If they differ, the request fails
with `changed on disk` and the edits stay in memory. Save under a different name to keep both versions.
A file that somebody deleted or moved away is written anew at its path. On the Mac a save through a
symbolic link writes the file behind it and keeps the link. Under Wine the new file takes the link's place.
An explicit Save As to a different existing file still replaces that file. Studio checks again before
replacing a file, including after a sharing violation. This cannot detect an in-place edit with identical
length and timestamp, or a change between the last check and the rename.

**Another program holds the engine's own files.** On Windows a program opened every new file of the engines, such
as logs and settings, and let nobody else have it for up to 2.5 s, as a virus scanner can. Studio crashes at its start
when the settings of its crash reporter (`logs\crashes\settings.dat`) are held; the engine gets a file of its own then.
Tests with a server and two players started one after the other all the time, and no engine ended.

**No space during a save.** On Windows, Wine and the Mac we made the write fail with a disk-full error after
4 KiB. The old file was unchanged. Rodium removed the incomplete new file and could save elsewhere.
We also filled a Windows NTFS volume to zero free bytes. Save and Save As reported the lack of
space, the original was unchanged and `unsaved` stayed true. Keep the session open and retry
`save` after freeing space or give it a `path` on another drive.
When two editors race to create the same new file, only the one that created it may remove a partial write.

**A kill in the middle of `save`.** To replace a place, Studio writes a temporary file and renames it
over the old one. We saw `NAME_Saving_XXXXXX.rbxlx` beside the place under Wine and
`NAME_AutoRecovery_XXXXXX.rbxlx` in the engine's `AutoSaves` folder on Windows.
A kill before the rename can leave the temporary file behind. In 18 kills at random moments while
saving a 27 MB place (12 of the engine and 6 of the driver), the file was the whole old one 7 times
and the whole new one 11 times. It opened again each time. If another program blocks the rename for more
than two seconds, `save` reports an error and the old file stays intact.

On Windows, Wine and the Mac we locked the destination, requested a save and killed the engine,
then repeated the test killing the driver. The old file survived each time. On Windows and Wine we
could reopen it, save and start Solo. On the Mac the complete new file also survived in both tests.

**Several copies of one linked package.** Studio 0.751 can save one shared definition and the
changes to each copy. In a place with six copies, reopening that file added 571 overlapping parts
and 581 models. The headless editor now saves each copy in full by default
(`FFlagExtractPackageDefinition_Dehydration`). It keeps explicit settings and reads both formats.
Saving an existing file in full preserves any duplicates already in the scene.

**A package version that Roblox does not give out.** Ordinary Studio 0.751 ends when
`PackageUIService:SetPackageVersion` asks for one, as `rbx pu` does. Rodium goes on, and the caller gets the failure and Studio's reason, such as `Set package version error: Request Failed`.
Roblox's own words for it are a warning in the output just before.

**Closing a place just after opening it.** Studio checks whether the place needs a Lighting update.
Closing can cancel the check before it answers. Studio 0.751 then tries to read the missing answer
and crashes. On Windows and Linux, headless lets that check finish without showing a prompt.
The update still runs when the check calls for it.

**A script that runs out of time while its test closes.** After ten seconds Studio asks whether to stop a busy
plugin or command. When a test ends, Studio frees what asks while scripts of that test can still be at work, and
the next one to run out of time reads the freed memory. That ended ordinary Studio on the Mac. In
headless such a script ends with the usual timeout error. The question for a busy
plugin comes as before.

**A Humanoid that gets another root part and is destroyed.** The physics threads go by a list that each body keeps
of its joints. Studio 0.751 doesn't renew the old body's list when the root part changes, so that list still names
the Humanoid after it is gone. In Run, a script renamed the limbs of forty Humanoids, moved the Humanoids and
destroyed them. That ended the engine within seven rounds. In headless on Windows and Linux both bodies
renew their lists, and 48 such rounds in Run and Solo went through.

**A server that is asked to end while it is closing.** Studio's processes pass on news in a task of its own, which
still ran after the object it was for had been deleted. The second request to end could then crash a server at the
very end of a test. On Windows and Linux such a late task is dropped.

**A Stop before a script hears what it asked for.** A script can ask to be told when stored data has been read, and
Studio tells it in a later task. If a Stop had destroyed the script by then, Studio 0.751 ended, together with the
place in Edit. Now only that task ends, and those after it still run.

**A `SoundService.DistanceFactor` that is far too large.** Studio works out how a sound's pitch changes with its
movement from the speed of sound in studs, and that overflows from about 1e36 up. The mixer then read far outside the
sound and Studio ended, in Solo together with the place in Edit. On Windows and Linux the sound keeps its pitch
instead.

**If `rodium` is ended from outside.** On Windows and Wine, what was not saved of a place is then
told by the next `open` of the same place: its answer has `"recovered":[{"copy":…,"age":…}]`, with one entry
for each session that was ended, the path of the copy, and how many seconds ago it was made. The copy lies
beside the port's `FILE`, or in the temporary folder without `--listen`. It is told once.
After a kill that is Studio's last recovery copy (below). Where the end is announced, the place is saved
to a copy first. Windows waits about 5 seconds for that when somebody closes the console, signs out or
shuts the computer down. With `--listen`, `FILE.recovered` tells of that copy, as after the idle timeout.
An agent's session over MCP is saved the same way when its program closes stdin or stops reading without a
`close`. Other programs that close stdin discard changes, as an explicit `close` does.

**If Studio crashes.** On Windows, Wine and the Mac, headless asks Studio for a recovery copy
five seconds after the first edit. The first edit after each copy starts the timer again.
Nothing else gets at the place while Studio copies it. That takes 0.05 to 0.3 seconds in most places but
about 2 seconds in one of 215,000 instances, and 0.7 on an M1 Pro. A copy that takes 0.4 seconds or longer
therefore waits until nobody has edited or asked for anything for as long as the last copy took, which is at
least one and at most five seconds. Requests of a plugin's own program on this computer, such as `rbx`, count too.
If somebody asks for something while such a copy is under way, it is given up and made again in the next
quiet moment. In the place above a request then waits for up to half a second (0.1 on the Mac) because Studio can't be
interrupted before it writes the first part. Without any quiet moment a copy is made anyway, and that one is
finished: 6 seconds after the first edit if it takes 0.45 seconds, 31 seconds if it takes one, two minutes if
it takes two and at the latest after five minutes.
A crash can then lose up to five minutes of work without a pause in a very large place.
A prompt Save avoids the extra write.
During Run and Solo, recovery keeps changes a plugin makes in Edit and leaves out changes in the running game.
We also ask for a copy before starting either test if there are new edits.
That includes tests started by a plugin through `StudioTestService`. Starting a test requests
the copy but does not guarantee that Studio has finished writing it.
`play` also requests a copy before launching a separate server.
On Windows and Wine the recovery worker gives the server's test copy up to two seconds
to go first, so Studio can write recovery data while the server opens the place.
Set `RENIUM_ENGINE_OFF=server-recovery` to skip this wait.
On Windows and Wine, `stop` cancels a server launch that is still waiting for recovery.
Studio still checks whether recovery is enabled. A busy editor can take longer to finish the copy.
Early copies on the Mac require a Studio version whose edits headless can track.
A copy can pause editing. The same 13.5 MB place produced a 5.8 MB recovery file on Windows
and the Mac. Studio took 1.4 to 1.6 seconds to write it on Windows and about 0.6 seconds on the Mac.

On Windows and Linux, a recovery that took at least 100 ms can finish while Edit sleeps.
The worker now returns its free pages as soon as the copy is complete and no test is starting
or running. In a 42.6 MB place, eight seconds after a recovery, private memory on Windows
Server fell from 625 to 549 MiB. On Linux, anonymous memory plus swap averaged 494 MiB
instead of 580 over two starts each way. A later cleanup could already return those pages.

On Windows and Wine, a server and clients end with the editor's engine, so the copy is always the
edited place and never one that a test's process made of its own.

A copy is called after its place. A name of more than 100 characters is shortened, or the copy could not be written.
With `--listen FILE`, open the `copy` named in `FILE.recovered` and check its contents before saving.
The `age` is in seconds. When Studio crashes, edits since the last complete copy can be lost.

**When only `rodium` is killed,** the editor still saves every edit that was not saved, writes
`FILE.recovered` itself and ends. A small place takes a few tenths of a second, one of 60,000 parts one to three. The copy
is in `%TEMP%\renium-headless-<driver PID>-*\AutoSaves` (Wine's Windows temporary folder on Linux), and beside the
place as `NAME.recovered.rbxl` if that disk is full. On the Mac it is `Renium_0.rbxl` in
`<bundle>/s-<driver PID in hexadecimal>-*/Library/Application Support/Roblox/RobloxStudio/AutoSaves`.
We killed the driver in Edit, during Run, Solo and a server test, while those started and in the middle of a
save. Each copy held the last edit and nothing that a test had made. A test ends at once. The place can be opened
again right away, and the next start keeps folders with complete copies.
A script without end is stopped for it after ten seconds, whatever `ScriptContext:SetTimeout` says. An editor that hangs in another way ends after a minute or two, and the copy from before remains. A kill of the
whole process tree ends the editor too.

**A server with a stuck script.** In ordinary Studio 0.751 under Wine, a server with a `Heartbeat` listener
that never yielded was still running 42 seconds after `EndTest`, with no sign of `BindToClose`. Without that
listener it finished its one-second save within two seconds. In headless, `stop` gives each script one second
at a time after a listener holds up a step for ten seconds. With that listener the save finished and the
server exited in 23 seconds. On a busy machine that takes longer, so `stop` gives a server 45 seconds before it
closes it, and more while other programs leave it too little of the processors. A save can still be cut short if
the server runs out of time or memory.

**Sessions that stood still, seen once each.** In a trial build that spread several screenshots asked for in the
same moment, one session stopped answering while a picture was being saved, `stop` too. That build was not
taken. The same loop with the released one, six sessions side by side, two processors for three of them, went
through 117 sessions in nine minutes without it.

In another trial build, on 25 December, a test with a server and two clients went wrong step by step: the
second client's picture came without its images, `stop` took 30 s because the server did not end and was
closed, and in the test behind it the client never came. From just before the picture on, one of Studio's writes
to its asset database (`rbx-storage.db`, which all engines of a Windows account share) waited 57 s for a lock.
No engine that was looked at held it, and it was still held when the server and both clients were gone. Roblox
answered some requests with 429 (too many) when that session began. The machine had more to do than it has
processors. Afterwards 146 such tests in up to six sessions at once, each with pictures and a test for one
player behind it, took their usual time, and the database was never busy. Why either happened is not known.

## How it works

One Qt event, `RenderViewUpdate`, drives both the scripts' render step and the drawing: it sets the
view's size, runs PreRender, RenderStepped, BindToRenderStep and the camera, then `renderPrepare` and
`renderPerform`. Without any view it returns before the render step, so the step needs a view, but not
a renderer.

- Studio makes its view in one function. Rodium, it returns a stand-in with the view's 69 virtual
  methods that draws nothing. The stand-in writes what `renderPrepare` leaves for scripts to read:
  the viewport size, the UI root's size and insets and `NearPlaneZ`. In Edit the size is there from the
  moment the stand-in gets its DataModel, so a plugin's first line reads it. In a test it comes with the first
  frame, behind its render step, as in ordinary Studio: until then scripts read 1, 1, and Roblox's chat hides
  itself on a small touch screen. The UI root has it before that step, which lays the interface out, so a script
  that hears of the camera's new size finds its `ScreenGui` in it too. Without a simulated headset the stand-in puts the head, the hands and the floor at the origin in every
  frame, as Studio's view does.
- For a frame the real view is made and takes the stand-in's place through Studio's own scheduler,
  which rebuilds its renderer around dialogs the same way. It is drawn until the engine says that
  everything on view is loaded. Ten seconds after the last frame it is released: where the processor draws, it
  takes up to 1 GB, and another one 1 to 2 s. `--linger` sets the seconds. Half of those are four requests to
  Roblox, one behind the other, for where the ground's textures lie: Roblox lets the engine keep that for one
  second, and an answer from far away takes longer. Even with the files on disk, a large place
  can need thousands of asset locations for the first picture. On Windows and Linux the headless
  editor asks for three batches at a time. `RENIUM_ENGINE_OFF=asset-batches` leaves Studio's default in place.
- Rodium leaves the MaterialVariant alpha mode beta up to the user's settings. Studio 0.751
  also enables it at random in 5% of engines. That changes how Overlay looks and makes Studio
  rebuild saved texture packs. On Windows and Linux, `RENIUM_ENGINE_OFF=material-packs` restores
  that random choice.
- A part can move and go back to sleep between pictures. Studio can stop tracking its lights and
  particle emitters before a frame shows the move. On Windows and Linux the headless renderer
  queues one last update so the next picture shows them in the right place.
- An infinite diagonal or maximum field of view can leave Studio with an undefined vertical
  angle and crash it while drawing. When the property change signal arrives, headless restores
  the last finite angle it saw, or 70 degrees if the camera was already invalid when selected.
- A style rule for a class and a tag, such as `Frame >> .a`, within a rule for a pseudo element, such as `::UICorner`,
  ends ordinary Studio as soon as an interface uses the sheet. Rodium passes over that inner rule, which can match
  nothing (`headless.rs`, `style_parts`; on the Mac `view.mm`, `nextPart`).
- On Windows and Linux, the engine fills each run of identical terrain cells in one pass and checks
  rows of 32 cells in groups of four. It copies a contiguous grid in one pass and enters the
  row table's allocation tag only when the table is new.
  Set `RENIUM_ENGINE_OFF=terrain-runs,terrain-rows,terrain-grid` to compare
  with Studio's original loader. When drawing solid terrain, the engine looks up grass once per grid.
  The renderer also uses 128-bit arithmetic for geometry keys. To compare those two changes,
  set `RENIUM_ENGINE_OFF=terrain-cells,render-key`.
  Each change applies only when the preparer recognizes the corresponding Studio function.
- When the preparer recognizes the queue options, the test server gives its terrain packet queue a full frame to work.
  A player counts runs to find the end of each 16×16×16 chunk and lets Studio decode it
  when applying the terrain. On Windows and Linux, use `RENIUM_ENGINE_OFF=terrain-queue,terrain-length`
  to compare with the original scheduling and double decode.
- On Windows and Linux, the headless editor can load several levels of detail
  from the same texture file together while drawing an intermediate frame on the CPU. Studio still
  chooses the resolution. Set `RENIUM_ENGINE_OFF=mip-levels` to compare with one level at a time.
  For a still picture the CPU renderer can also build queued terrain while other files download.
  Set `RENIUM_ENGINE_OFF=terrain-first` to disable this overlap.
- The headless editor loads terrain textures as it finds their materials.
  Painting with a new material can then need a download.
  On Windows and Linux, `RENIUM_ENGINE_OFF=terrain-on-demand`
  restores Studio's prefetch of the remaining textures after the view settles.
- The engine loads an image when it draws it. Without a renderer, an `ImageLabel` or `ImageButton` whose
  `IsLoaded` a script asks for is looked for five times a second for as long as it asks, and one that could
  be seen on a `ScreenGui` or in a plugin panel is downloaded with `PreloadAsync` without drawing a frame.
  A `ScreenGui` in storage is ignored. One in `StarterGui` shows in Edit and its copy in `PlayerGui` shows
  in Play. Studio skips images that are hidden, off the screen or clipped away. At `ImageTransparency = 1`
  it still loads an `ImageButton`'s texture, but skips an `ImageLabel`'s.
  A `CanvasGroup` clips even with `ClipsDescendants` off. Scroll bars narrow the visible part of a
  `ScrollingFrame`. Rotating a container or its parent turns off clipping by that container.
  If a script clears or replaces a loaded image while it is hidden, `IsLoaded` keeps reporting the old
  texture until the next check in view.
  Closing a panel releases its images. Of an image in the world, on a `SurfaceGui` or `BillboardGui`,
  only a picture tells.
- A script can wait for what only a picture brings: such an image in the world, and `CaptureService`'s
  pictures of the game. Then one is drawn that nobody else asked for: for an image at most one a second for
  as long as the script asks. Both sides of a test are drawn for it, whichever is on view. The renderer
  stays for five seconds after the last. A game's screenshot waits until the scene is loaded, up to 30 s with
  a renderer that has just come. Its first frames lack the sky, textures and characters.
  `SceneTriangleCount` and `SceneDrawcallCount` of `Stats` count what a picture shows, so frames are drawn
  while a script reads them. Where that is slow, as without a graphics card, it pauses for up to 4 s after
  one second or so, and the counts stay as they are meanwhile. Otherwise the game would run at a few steps a
  second for as long as it reads them.
- `ContentProvider:PreloadAsync` waits for the renderer to load images. A switch of the engine's own,
  `DebugContentProviderSkipPreloadFromTextureManager`, makes it download them itself; the mode turns
  that on. A download alone does not mean a texture loaded. For a fresh image asset ID given
  as text, the callback reports `Failure`. A `Decal` or `ImageButton` can share its texture
  with that ID, even in the same call.
  An `ImageLabel` loads its own copy and leaves the text request unchanged.
  On a test's server Studio has no renderer to wait for, and an image, a `Decal`, a font or a plain
  number there never answers. That is kept.
- A test that ends while its client still takes the place in would leave that client's world in memory, 2 MB and more
  each time. Studio's own cure waits behind its switch `ReplicatorClearPprTasksOnRemoval`; the bundle turns
  it on. On a busy machine, where a quick test takes 3 s, 30 of them left 430 to 440 MB at rest before and
  303 with it.
- Each test also opens about ten connections to Roblox, and the engine kept the last 65 of them, 0.15 MB each. And it
  keeps freed blocks of 32 bytes for later, 47,000 of them, among which every test leaves new ones. The bundle sets both
  lower, to 8 connections (`HttpCurlConnectionCacheSize`) and none of those blocks (`PooledControlBlocks`).
  After 34 tests in a row without a rest the engine takes 483 MB with it and 513 without, 285 and 304 at rest. The tests
  take as long as before, and so does loading 200 pictures from Roblox. It does not end the growth.
- On Windows and Linux the headless editor can download 64 files at once instead of 16. The first picture of a large
  place can need thousands of files from one host, and the further away that is, the longer each one waits.
  Studio runs twice as many transfers as the value of `HttpCurlMaxCachedHandlesPerHost`, which we set to 32.
  It still keeps only eight connections for reuse. To compare, set `RENIUM_ENGINE_OFF=asset-downloads`.
  On the Mac the prepared app sets the same limit of 32 for the editor and its test processes.
- While a picture waits for files, the headless editor draws the next frame at once if 16 or more have arrived, and
  otherwise after up to a tenth of a second. Drawn all the time, they kept four processors busy for as long as a
  slow connection needed. The last uploads get every frame. To compare, set `RENIUM_ENGINE_OFF=picture-rest`.
- Studio asks Roblox for each image as converted for the graphics card. Where there is no such copy, because the
  image is archived, belongs to somebody else or was never converted, Studio waits two seconds and then asks for
  the original. It now asks at once, so a few such images no longer hold up the first picture of a place. After
  a network fault the two seconds stay. To compare on Windows or Linux, set `RENIUM_ENGINE_OFF=picture-retry`.
- Each copy of the place that a test makes reads the file with Studio's own scripts, 19 MB, and checks Roblox's
  signature on it. Studio puts that check off until its start page is on view, or 15 seconds after the first copy,
  and keeps each file until then; there is no start page here. The check now comes at once, by the call Studio's
  start page makes, so quick tests in the first 15 seconds no longer add 40 MB each.
- On Windows and under Wine, engines using the same bundle share the text of Studio's scripts.
  `renium-prep` puts one copy in `patch-text.pack` (81 MiB before disk compression), and beside it the part of
  Studio's file that holds the texts, with a short mark in place of each. Studio still reads the original file
  and checks its signature, but takes that part from the pack if its size and checksum are those that
  `renium-prep` unpacked, so nothing is unpacked for a test (`patch/text.rs`). Each process releases
  the mapping when the last script and patch reader let it go. To compare, set `RENIUM_ENGINE_OFF=patch-text`.
  In an empty place on Windows Server 2025, seven seconds into each test, private memory in MiB fell from
  613 to 529 in Solo, 372 to 299 in Run, 383 to 304 on a separate server and 532 to 441 for its player.
  Each working set can still include the whole file. Count it once when sizing a machine for several engines.
- Meshes that an older Studio saved have their collision shapes in an old format. Studio converts them as it reads
  a place, one after another on one thread, and stops after three seconds. What is left it converts again for every
  test. Here each shape is converted once, on up to eight threads, and Studio gets the result for every mesh that has
  it. A finished game with 1,476 such meshes has 449 shapes: 0.2 to 0.4 s when it opens and nothing in a test,
  instead of 3 s and 0.9 to 1.6 s. For every mesh the result was compared with Studio's own, and they were the
  same. To compare, set `RENIUM_ENGINE_OFF=shapes`.
- The engine asks Roblox four questions when it starts, for its settings first, and stands still until the answers are
  there. They are public and the same for everybody, so headless asks them while the engine is still being loaded and
  passes each answer on once (`first_answers.rs`). The local listener can deliver other replies while
  waiting for a server to answer or for Studio to read a large response.
  At the start of each test with players, the driver fetches a fresh copy of the public
  OpenID configuration over the editor's existing connection. The server and each player
  can pick it up once. Each process still makes its own machine and experiment checks.
  The engine asks Roblox itself if an answer is missing or fails to parse as a JSON object.
  A rate limit or a 503 with `Retry-After` goes to Studio
  with the requested delay, without an immediate second request.
  To compare, set `RENIUM_ENGINE_OFF=first-answers`.
- The scripts of the plugins in Studio's plugins folder are compiled on up to four threads while a place loads, instead of
  one after another on the main thread once it is there. With the plugin of `rbx`, 3.9 MB of text, an opened place
  gives its first answer after 0.17 s instead of 0.64. To compare, set `RENIUM_ENGINE_OFF=plugin-bytecode`.
- On Windows and Linux, `prepare` and tests started by plugins now use Play's check for long runs of data
  in place scripts. Studio compiles those modules when the game requests them. In Game A this cut the
  bytecode kept for a prepared Solo from 30.3 MB to 8.4 MB.
- Zappy brings a script of 21.7 MB. Studio compiles it on opening a place and in every copy of every test. On all
  three systems the engine keeps up to 16 compiled scripts in `compiled` beside it. If it cannot write there on
  Windows or Linux, it uses `%LOCALAPPDATA%\ReniumStudio\compiled` for that user. The key includes the Studio
  release. Only scripts of at least 256 KiB that take a quarter of a second or more to compile qualify.
  On a Mac the first command with Zappy took 5.56 s
  the first time and 0.08 s on the next launch. On Windows Server 2025 it took 0.2 s instead of 19, and a test
  started in 2.5 to 3.7 s instead of 23. The same switch turns this off on Windows and Linux.
- Studio also counts its starts at Roblox, and for two of these counters its main thread waited until Roblox had
  answered, up to a second each. They are sent as before, but the start goes on without that answer
  (`RENIUM_ENGINE_OFF=counters`). When the engine closes, it waits as Studio does. With both, a game of 2,669 instances
  opens in 2.2 s instead of 2.4 on Windows Server 2025 and in 3.4 s instead of 4.2 under Wine, the middle of seven and
  of five or six openings each, in turns.
- The editor also shares the scripts of Studio's built-in tools through `plugin-text.pack` (9.2 MiB).
  They can outlive a test, so they have their own mapping and the patch can still go away after Stop.
  Separate servers and players skip this file. In a small place under Wine, private memory in MiB
  went from 200 to 190 in Edit, 501 to 490 in Solo and 305 to 299 in Run, 11 seconds into each test.
- When Solo starts while the last test is closing, the allocator waits 32 ms before returning
  freed pages to the system so the new server can reuse them. The usual 1 ms delay resumes once
  the server is running or the start is cancelled. Set `RENIUM_ENGINE_OFF=restart-pages` to keep
  the 1 ms delay throughout.
- Studio finds a mesh, an object's tags or its attributes by a hash of their bytes. Nearly all are
  empty, but what reads a file or copies a property hashed each empty one again, with memory that all
  threads share, and looked for it under one lock. In Game A that was about 600,000 times for one
  Solo. It now gets the empty one that Studio keeps ready. `RENIUM_ENGINE_OFF=empty-shared` compares.
- After a headless test loads, the engine returns unused pages between live allocations on the same
  thread that returns them after Stop, 1.5 s after the test's Luau VM is there. In Solo and Play Here it does so
  as soon as the server runs: reading the scripts for both copies leaves 30 to 60 MiB free among what stays, and
  the client takes as much again half a second later. In a client it waits for the
  end of the first step, in which its scripts start: on a busy machine the pass held that step up. A client
  frees more as it starts, so Solo and separate players get a second pass. With a small place under Wine
  the first pass took Run from 306 to 283 MiB and two Solo tests from 528 to 515 and 557 to 519 MiB.
  With two passes, four Solo tests used 485, 492, 487 and 534 MiB eight seconds in. On Windows Server
  2025 two used 488 and 489 MiB, and a separate player used 415 MiB.
- While a headless test loads its scripts, Luau uses 10 KiB pages. The allocator fits 51 of them in
  512 KiB, leaving 2 KiB for the header and spare space. With 16 KiB pages it fit 31 and left 16 KiB.
  A few long-lived buffers can keep a whole page alive, so some buffers use smaller pages.
  Single large objects and pages allocated after startup keep their usual page sizes.
  Compared with smaller pages for just two kinds of buffer, two pairs of Solo tests in a place
  with 62,000 instances on Windows Server 2025 averaged 899 MiB of private memory at 14 seconds, down from 903. The change
  in an empty place under Wine was small. Eight separate players averaged 274 MiB of anonymous memory
  and swap at 30 seconds, down from 275.
  On Studio 7511605, the editor and separate players group coroutines and initial stacks by size.
  Strings and closures that outlive the coroutines then keep fewer pages alive. In a place with
  just a floor, 39 seconds after Play, two players together averaged 536 MiB of private memory on
  Windows, down from 549, and 482 MiB of anonymous memory and swap under Wine, down from 491.
  In an empty Solo under Wine, four starts averaged 306 MiB after ten seconds, down from 312.
  Set `RENIUM_ENGINE_OFF=luau-pages` to use Studio's usual page sizes and allocation classes.
- The next test gets the returned pages back, so that it fills the gaps first. Right behind a Stop they now come
  back when the last test's client is gone, just before the scripts are read, and no longer at the request, when
  they came on top of everything that test still held.
- While Roblox's interface loads in the client's first step, its garbage waits, and is then collected in one go
  before the pass over the client (`RENIUM_ENGINE_OFF=client-gc`). With these three, in a small place on Windows
  Server 2025, old and new side by side, the highest private memory of a test was 569 MiB instead of 585 right
  behind a Stop, the middle of 32 starts each, and 530 instead of 563 while the client starts; resident 718
  instead of 741. After three seconds of rest it was 515 instead of 530, ten starts each. Under Wine the resident
  peak of nine tests in a row was 818 MiB instead of 837.
- Five seconds after the second pass, a third picks up memory freed since then. After Stop the
  allocator gets the held blocks back before we look for gaps again, so it can return whole pages.
  Two more follow 20 and 40 seconds after it: a Solo in an empty place then had 380 to 382 MiB after 30 seconds
  instead of 394 to 397, and 388 to 390 after 60 seconds instead of 397 to 406.
  Across three Solo tests in the same process on Windows Server 2025, private memory at 14 seconds
  fell from 510, 511 and 512 MiB to 497, 500 and 499 MiB. Seven seconds after Stop it fell from
  223, 217 and 219 MiB to 211, 212 and 210 MiB. `RENIUM_ENGINE_OFF=play-holes` skips the Play passes.
- The editor beside a separate server also makes one pass when the server starts, even if the
  editor has already parked. Otherwise free pages from Open or a preceding Solo can stay until
  Stop. In Game A, seven seconds into a two-player test after Solo, the editor averaged
  701 MiB before and 580 after on Windows, 620 and 523 on Linux. Starting directly from Open,
  the averages were 615 and 534 on Windows, 513 and 478 on Linux. We ran four pairs on Windows
  and two on Linux, in both orders. The background pass took 18 to 118 ms.
  When a Solo has just stopped, this pass also returns the small blocks held during Solo
  so the allocator can free whole pages. In a second comparison after Solo, two pairs per
  system, the editor went from 580 to 568 MiB on Windows and from 525 to 516 on Linux.
  The pass took 124 ms before and 146 after on Windows, 87 and 102 on Linux on average.
  If Solo's server is still finishing its scripts when that pass starts, the editor makes
  another pass after Studio destroys the server. With a five-second `BindToClose` in Game A
  on Linux, the tests overlapped four times before this change and four times after. Eleven
  seconds into multiplayer the editor used 554 to 566 MiB before and 505 to 509 MiB after.
  On Windows we saw one overlap before the change at 622 MiB and two after it at 567 and
  566 MiB. The extra background pass took 89 to 102 ms on Linux and 127 to 139 ms on Windows.
- A separate thread checks every 30 seconds during Play and runs another pass if private memory
  has grown by 8 MiB since the last one. As after Stop, each pass can reclaim about 6 MiB from the
  stacks of unused fibers. A server used to reserve 9 KB each for 1,023 players. It now reserves space for 100
  (`MaxClients`). In an almost empty Solo on Windows Server 2025, private memory in MiB:

  | | 2 s | 8 s | 14 s | 60 s | 240 s |
  |---|---|---|---|---|---|
  | before | 521, 518, 493 | 476, 493, 486 | 484, 501 | 520 | 554 |
  | now | 462, 479, 470, 462 | 458, 475, 466, 458 | 466, 482 | 497, 488 | 519, 516 |
- As objects disappear during Play, the blocks held between them can keep entire allocator pages
  from being freed. Later passes first return the blocks held by other passes after loading, plus
  blocks of 8 KiB and up held during loading. In two eight-minute Solo runs on Windows Server 2025,
  the character kept falling and respawning in an empty place. Private memory in the last minute
  averaged 401 MiB before the change and 377 MiB with it. The median time per background pass
  after the first minute rose from 159 to 220 ms on the busy machine.
  The check every 30 seconds now calls for a pass when private memory falls by 8 MiB as well as when
  it rises that much. A large allocation can go away while smaller objects still hold whole pages.
  In a Windows test a script freed a 64 MiB buffer and kept one in sixteen of 4,608 `StringValue` objects
  holding about 12 KB each. At 103 seconds private memory fell from 485 to 432 MiB in Solo and from
  281 to 217 MiB in Run. The extra background pass took 184 and 121 ms respectively.
- Every engine process has a task scheduler that makes all its objects when it starts, for 1,024 threads and 16,384
  tasks, 7.7 MiB. A test has some fifty of the one and a few hundred of the other. The passes at rest and in a test
  now return the pages of those that never had a use, 7.2 MiB, and the limits stay: when no list has an object left,
  one gets its own back. That happened once in five tests (`RENIUM_ENGINE_OFF=task-pool`). On Windows Server 2025
  the editor beside a server test takes 159 MiB instead of 166 to 168.
- The scheduler also kept every fiber stack it ever needed. The same passes now keep one spare per size and
  processor group. The others leave the scheduler's lists at once and go back to Windows ten seconds later or at the
  next pass after that, because a thread that was held up while it took the same fiber from the list of a lock can
  still read its first word. Studio makes more on demand. After eight Solo tests with
  captures and two local server tests, 17 seconds after Stop, the editor's committed fiber stacks fell from
  7.7 to 3.8 MiB on Windows Server 2025 and from 6.4 to 2.6 MiB under Wine.
- Several calls to `MarketplaceService:GetProductInfo` can wait for one answer. Stop can drop
  the last producer. Once every caller's game is gone and only the waiting tasks hold the
  answer, Studio can wake them and reuse their stacks. Five Solos that each started 18 such
  calls in `BindToClose` left 90 tasks waiting on Windows and Wine. All 90 now finish.
- A texture pack for a `SurfaceAppearance` can lose its last task when a test ends.
  Studio kept the whole place waiting for that pack. An upload now remembers
  which test made it. Its reply takes a reference to the place only if that test
  is still open, so Stop need not wait for Roblox. Once only the pack queue and
  the scheduler hold the closed place, the editor removes its empty queue and the
  scheduler lets go. The editor checks for the last reference even after the
  final heap pass or while another test is running.
  In a Solo that stored 100 MB on `game` and stopped while
  80 appearances loaded, the editor settled at 116 MiB instead of 231 on Windows
  and 97 MiB instead of 204 on Linux.
- Studio reads two tables of its interface's texts in every engine process, 27,476 texts in 14 MiB, and a
  whole start asks for about a thousand of them. `renium-prep` now writes them into one read-only file of 16 MB
  beside the engine, which all engines share, and Studio's `translate` answers from it
  (`RENIUM_ENGINE_OFF=studio-text`). The file holds all of Studio's languages; an engine reads its own one's part.
  In each of the 19 that Studio offers outside China the answer to every text was compared with that of Studio's own
  tables. Studio's edition for China makes its table as before. In Turkish, against both of Studio's tables, private
  memory is 84 MiB instead of 93 in the editor, 99 instead of 112 in a test's server and 230 instead of 242 in its
  player (Linux).
- Every start also read Studio's descriptions of all classes, 9 MiB, to mark one member in them. In headless their
  first real use now reads and marks them, and the hidden Insert Object list no longer asks for them
  (`RENIUM_ENGINE_OFF=descriptions`). With these two, private memory in MiB on Windows Server 2025:

  | | before | now |
  |---|---|---|
  | editor at rest | 161, 156 | 132, 131 |
  | editor beside a server test | 159 | 134 |
  | server with one player, 14 s | 330 | 303 |
  | that player, 14 s | 473 | 452 |
  | Solo, 14 s | 466, 493 | 447, 442, 446 |

  The hidden Properties panel could still load the descriptions at Stop. Skipping its rows
  also saved memory in repeated tests under Wine.
- The hidden Diagnostics panel no longer makes a copy of the `Stats` tree. After eight Solo tests
  with captures and two local server tests under Wine, the editor had 892 fewer rows and 1,784 fewer
  callbacks. Those objects alone kept 452 KiB of pages in use 17 seconds after Stop. Scripts still saw
  the same Stats service, root names and descendant counts (`RENIUM_ENGINE_OFF=diagnostics-view`).
- Roblox's interface goes on making garbage in a test's client, and Luau's collector waits until its memory has grown
  by a quarter. The client collects in small steps once it has grown by 16 MiB
  (`RENIUM_ENGINE_OFF=interface-gc`). During picture cleanup, 2 MiB is enough to start those steps.
  The game's scripts have a memory of their own, which stays as it is.
  Four minutes into an almost empty Solo on Windows Server 2025, private memory was 471 and 473 MiB instead of 498
  and 479, and the engine used 72 and 75 seconds of one processor in three and a half minutes instead of 73 and 71.
- Each copy of the place that a test makes had all of Studio's own scripts in it, 58,488 with their folders, though a
  server uses a fifth of them and a client two thirds. `renium-prep` now also writes `patch-tree.pack` (13 MiB), Studio's
  file taken apart: what every copy starts with, and 4,058 folders and modules whose contents wait there. Each has an
  empty list of children until something looks into it; then the engine's own reader adds what belongs there, before
  the answer. All script functions that look at children are covered, and so is the engine where it asks for a child by
  its name (`patch/tree.rs`). Events for added instances stay silent, as a script finds all of it there from the
  start in Studio too. That is done at the three calls that raise them for a new child. The function they share with
  many other signals stays as Roblox made it: `rbx` checks its code and only then follows what changes in a place.
  Otherwise it compares the whole place with every push (3 s instead of 0.6 s in a small game) and refused to push a
  script with Windows line ends for a second time. Only parts of CoreGui and CorePackages wait, where the scripts of
  games cannot look. One difference is left, and only Roblox's own scripts could see it: their `game:GetDescendants()`
  goes without what waits in CorePackages, all folders and modules. One of them asks for that whenever a player
  starts, to find microphones. If a patch is not the one that was taken apart, it is read whole
  (`RENIUM_ENGINE_OFF=patch-tree`).
  The worker making a player's copy reads the packages used at startup in a blank place. Solo,
  Play Here and separate players use the same list. It records only the Studio patch stamp and one
  byte per package. If the patch or package count differs, the first client learns the list for
  that patch in `%LOCALAPPDATA%\ReniumStudio\player-packages`. A later editor can use it immediately.
  When Studio takes the copy, the worker finishes the current package and leaves the rest to the
  usual reader (`RENIUM_ENGINE_OFF=patch-client`). No instances carry over between tests.
  In an empty place on Windows Server 2025, 14 seconds into each test, private memory in MiB was 400 and 399 instead
  of 430 and 432 in Solo, 188 instead of 211 in Run, and 175 and 350 instead of 204 and 358 for a separate server and
  its player. Under Wine Solo took 344, 341 and 338 MiB instead of 377, 383 and 372. Tests start no slower.
  Packages began at 40 instances then, 699 of them. They begin at 5 now, so a client reads 34,437 instead of 40,069 of
  the 58,488 and a server 4,114 instead of 11,931. The engine told Roblox twice of each model with hashes of scripts,
  which took a third of the time for a package. Now only the patch itself counts, as in ordinary Studio, and a client's
  2,026 packages take 372 to 470 ms, no more than the 424 did. Studio's search for doubled ids starts with small tables.
  Against the build before, with two more passes over the free pages of a Solo (below), three tests each in the same
  minutes, private memory in MiB in an empty place:

  | | before | now |
  |---|---|---|
  | Solo, 8 seconds in | 381 to 385 | 368 to 373 |
  | Solo, 30 seconds in | 394 to 396 | 368 to 370 |
  | Solo, 60 seconds in | 397 to 400 | 382 to 387 |
  | server on its own, 9 seconds in | 158, 158 and 172 | 153, 155 and 157 |
  | its player | 302 to 313 | 296 to 310 |

  Started by turns, a Solo took 0.48 seconds less in eight pairs (error of that 0.14).
- A destroyed copy can keep its native data alive through a small Luau object. In Edit on Windows and Wine,
  when a command, plugin or scheduled script runs and the process's private memory changes by 4 MiB,
  the editor and plugin collectors take their usual small steps even if the script heaps hardly grew
  (`RENIUM_ENGINE_OFF=edit-gc`). The server and each player can hold the same objects. Five seconds after
  loading, each starts a collection. It then checks every half second for another 16 MiB of private memory
  growth. Once collection finishes, workers return the empty pages that held the copies.
- A separate server or player left its script memory to Luau's own collector alone, and a player kept what the load of
  Roblox's interface leaves behind. Both now collect as the editor and the client of a Solo do. And the garbage of that
  load no longer waits for its end, by when it had grown to 133 MiB. Collection starts at 72 MiB in a separate
  headless player and 48 MiB otherwise. It repeats every additional 48 MiB and once more at the second heartbeat
  (`RENIUM_ENGINE_OFF=client-gc`).
- Studio read the fonts of its own folder into the memory of each process, 4.3 MiB in every engine and 5 in a player.
  They are now the files themselves, which all engines share (`content.rs`, `RENIUM_ENGINE_OFF=content`).
- Every engine keeps 120,000 small objects ready, most of them for listeners of signals, and 1.9 MiB of buffers for
  sound, and every copy of a place 1,024 pairs of colliding parts: 8 MiB in an editor and 10 in a Solo. An empty place
  uses 3,600 of the objects. When a pool has nothing left, the engine asks its allocator; in headless it does so from
  the start (`pools.rs`, `RENIUM_ENGINE_OFF=fixed-pools`).
  With this, the script memory and the fonts together, private memory in MiB in an empty place, 14 seconds into three
  tests in the editor's process and 9 seconds into six separate ones, against the build before, in the same minutes:

  | | before | now |
  |---|---|---|
  | Windows Server 2025, Solo | 415, 416, 422 | 391, 389, 388 |
  | Run | 184 | 167 |
  | separate editor | 129 to 132 | 115 to 117 |
  | its server | 177 to 197 | 159 to 184 |
  | its player | 350 to 358 | 302 to 322 |

- Every pair of parts that touch has an entry in a table. From 16,384 entries on, the engine made it only 16,384
  larger each time it was full, and sorted every pair anew for that. 1,500 loose parts on one spot have more than a
  million pairs, and their first step of physics took about 43 seconds, during which the editor answered nothing. The
  table now doubles, and that step takes 13 to 18. What is left grows with the number of pairs: about 12 µs and 5 to
  7 KB for each, which is the engine's own work (`pools.rs`, `RENIUM_ENGINE_OFF=pairs`).
- On Windows and Linux, a server watches seven mouse and drag events per GUI object and six more per button,
  even in storage. Rodium now lets Studio install each watcher as the first listener connects. A listener
  already present when the object enters the game takes the usual path. In Game A on Linux, live signal
  allocations fell from 68.2 to 41.4 MiB in Solo and from 62.4 to 23.3 MiB on the server with two players.
  Separate clients are unchanged (`gui_events.rs`, `RENIUM_ENGINE_OFF=gui-events`).
- Every engine also makes room for what never comes: statistics of five times the size they can reach, 16,384 moves of
  a mouse, 100,000 packets at once in a server, and 1 MiB for the short-lived data of each of its two schedulers. And
  it keeps the text of its settings, 1.7 MB, which it reads once at the start. In headless there is room for twice
  the size, 256 moves, 4,096 packets and 64 KiB. What needs more asks the allocator or comes with the next read. The
  text goes when the engine first comes to rest (`pools.rs`, `RENIUM_ENGINE_OFF=room`, all but the schedulers).
  Private memory in MiB in an empty place on Windows Server 2025, three starts each, in the same minutes:

  | | before | now |
  |---|---|---|
  | Solo, 8 seconds in | 372 to 374 | 358 to 365 |
  | Solo, 60 seconds in | 383 to 385 | 376 |
  | separate editor, 8 seconds in | 113 and 114 | 110 to 112 |
  | its server | 153 to 156 | 143 to 157 |
  | its player | 299 to 311 | 293 to 300 |

- A server kept two buffers for each object it could send to a player, even objects out of streaming range.
  In a Solo in a place with 62,000 instances there were 53,447 pairs of 160 bytes per buffer, 16.3 MiB in all. Most were empty.
  The server now makes buffers as needed, the way it does for an object outside its replication table
  (`pools.rs`, `RENIUM_ENGINE_OFF=room`). This saves the pair once per object in a test, however many players join.
- Roblox sends the settings of all its programs, 30,000, and Studio doesn't know 22,000 of them. The engine keeps an
  object with a name and a value for each, 5 MiB in every process. Now it keeps the hash of the name and shares equal
  values. When anything looks for such a name, a script of Studio's with `DefineFastFlag` for example, the engine sets
  it then as it does at the start (`unknown.rs`, `RENIUM_ENGINE_OFF=unknown-settings`). With and without that,
  a script got the same answer for each of the 29,917. On Windows Server 2025, three starts each, the editor took 107 to
  109 MiB instead of 111 to 112, its server on its own 155 to 165 instead of 157 to 170.
- The headless editor uses Studio's single index of weak references to detect duplicate instance IDs
  (`FFlagStudioUseFastCollisionDetector`, unless explicitly set). In Game A this removes a second
  index of about 118,000 entries. Across four starts per build, 14 seconds after requesting Open,
  median private memory on Windows fell from 530 to 525 MiB and anonymous memory plus swap on
  Linux from 475 to 468 MiB. Both builds rejected duplicate IDs and preserved all 6,656 distinct
  IDs through save and reopen after cloning and undoing edits.
- A part's physics primitive and its body each take a 768-byte block in stock Studio. Loading a place
  creates the parts before it sets `Anchored`, which frees most bodies. Giving primitives their own pages releases
  whole pages of bodies. With Studio 7511605 and a place with 62,000 instances, private memory on Windows dropped from 382
  to 349 MiB in Edit, 893 to 886 in Solo and 1,724 to 1,644 across Edit, the server and two players.
  On Linux, anonymous memory plus swap fell from 340 to 333, 805 to 801 and 1,501 to 1,452 MiB.
- The physics engine groups nearby parts in cells. For 48-byte records, a 1,152-byte block used to
  hold 22. It now holds 24 (`RENIUM_ENGINE_OFF=room` turns this off). In Game A, nine seconds
  into Solo, the main `physics/broadphase` group alone fell from 72.8 to 69.5 MiB on Windows
  and from 72.7 to 69.5 under Wine.
- In the Windows and Linux bundle, a 392-byte script now takes 400 bytes instead of 448 and a
  648-byte primitive takes 656 instead of 768. This adds 16 bytes to blocks that used to take
  384 or 640. Preparation checks both page queues, the size calculation and all four alignment
  limits before writing a new copy of `mimalloc.dll` with these size classes. A missing or ambiguous
  match leaves all sizes unchanged. The publisher's signature covers the original only.
  The installed files stay unchanged, even with `--link`.
  In a pair of runs with another game, 12 seconds into Solo, private memory on Windows fell from 1,105 to
  1,069 MiB. Across the editor, server and two players it fell from 1,987 to 1,953 MiB.
  On Linux the corresponding figures were 1,009 to 998 and 1,655 to 1,645 MiB.
- Headless Edit starts ChangeHistoryService with an empty list. Studio can assign recording IDs
  and notify plugins without taking a snapshot of the place or tracking every edit for Undo.
- Commands that follow each other without a break keep the editor from coming to rest after Stop. Two seconds
  after the test's copies are gone, the same thread then collects beside them, and again 2 and 30 seconds later
  for what the engine's workers free meanwhile. The full pass still follows when the editor rests. On Windows
  Server 2025, four seconds into such commands after each of 12 Solo tests, the median private memory fell from
  302 to 229 MiB. The second pass took it to 218. Each pass also returns what the stacks of unused fibers grew
  by, which took off another 8 in the median of 12 tests. The commands took as long as before.
- About seven minutes after its start Studio renews its settings from Roblox, without a step of the editor that
  would bring the next pass. On Windows Server 2025 that left 20 MiB with an editor at rest until it closed. The
  write of the settings file now asks for the pass that also follows a picture. Side by side, private memory
  afterwards was 182 instead of 206 MiB at rest, 196 instead of 226 with steady commands and 539 to 550 instead
  of 576 to 584 in a Solo test.
  An editor at rest on Linux and one on an M1 Mac kept nothing of the same renewal, also without this.
- After a headless game lets go of its renderer, the same thread collects gaps left by the picture.
  In two Solo tests with grass terrain and realistic lighting on the Windows software driver,
  ten seconds after the fifth picture the game used 514 and 525 MiB, down from 575 and 560 MiB.
- On Windows, WARP can keep the 240 MiB shadow texture for three seconds after the renderer
  goes away. An empty WARP device on the background thread now trims the shared cache. With
  `linger` at zero, 200 ms after capture five of eight readings had been 766 to 780 MiB.
  All twenty readings with the trim were 518 to 540 MiB. Drawing still peaked at 1,448 MiB.
- Studio drops a mouse button's press within 16 ms of its last, in any window or test of the process, which its
  releases don't show. A script that clicked once a frame lost a third of them, and of 80 clicks in one frame one
  was left. Rodium takes them all. The setting is `FIntCLI20390_2`.
- After touch, `VirtualInputManager` moves the cursor but leaves the game in touch mode. A move in the
  game goes through `VirtualInput:SendMousePosition` instead. For targets where Studio refuses that call,
  `VirtualInputManager` still moves the cursor. The first mouse event turns off `HideCursorForNonMouseUsers`.
- Studio tells a tap (up again within 0.2 s), a long press (0.5 s) and a swipe (its speed) apart by the clock,
  which it reads once a frame. At 0.12 to 0.6 s a frame, as on an overloaded computer, taps were lost or became
  long presses and swipes ended as pans. While `input` plays, this one clock counts a frame as a 60th of a second
  at most and a `wait` as long as asked for. Everything else in the game goes by the real time.
- One picture is drawn at Studio's quality level 21. Recordings and `draw` are at the level Studio finds
  for the machine, as for a person. A level somebody set by hand counts for all of them.
- Studio slows a background window to 15 frames a second. Here every client keeps its full rate.
  The view of a test takes the focus at startup, for the scripts that wait for it.
- The engine finds one sound device, ours, which takes the samples in the time they would play. So sounds
  behave the same on a machine without a sound card, recordings have them, and nobody hears anything.
  Our device is no microphone, so voice chat has none. On the Mac a loudspeaker in use would also keep the
  computer from going to sleep. Studio asks for that itself only during a server test.
- Opening Game A in Studio 7511605 on Windows and Wine took 3,064 Vorbis codebooks, with only
  144 distinct sets of lookup tables. When FMOD reads the same definition again, the new decoder
  can use a live book's tables. Each sound keeps its own playback state. The last user frees the
  tables. This saved about 3.5 MiB of table data in Edit and 4 MiB each in the server and two players.
- Studio checks scripts for a plugin that calls `ScriptEditorService:RegisterScriptAnalysisCallback`,
  including unopened scripts in Edit. Only the DataModel with a listener needs those checks. After the
  last callback is deregistered, headless skips them again.
- `rodium` and its test processes set `RENIUM_NO_SHELL`. They leave the game's tree alone
  instead of following each change for Explorer and Properties. Edit still tracks unsaved changes and
  sounds. In a solo test under Wine, creating 36,000 IntValues on the client, changing each four times,
  reparenting and destroying them took 0.52 and 0.54 s of engine CPU, down from 1.05 and 1.07 s.
- Rodium skips building sample instances for the Insert Object menu. Scripts and
  plugins can still create those classes. On an empty place under Wine this saved 3.1 MiB of private
  memory in Edit (three starts each with and without `RENIUM_ENGINE_OFF=insert-object-menu`).
- Studio also leaves the Insert Service dialog empty when the DataModel changes. This avoids walking
  the class tree and looking up metadata for the list at each Play and Stop. Set
  `RENIUM_ENGINE_OFF=insert-service-dialog` to restore the list for comparison.
- Each solo test connects two click handlers to Studio's hidden Team Create status button. The button
  outlives each test. Rodium releases those handlers and their weak queue references immediately
  (`RENIUM_ENGINE_OFF=connection-indicator` restores them).
- Rodium releases the typesetter's shaping buffer and both glyph arrays when its last owner goes
  away. An empty test left 3,416 bytes of these allocations behind. Longer text grows both arrays.
  Set `RENIUM_ENGINE_OFF=typesetter` to compare.
- When a label uses `TextScaled`, Studio tries several sizes of the same text. Rodium reuses the font
  it found for a single character while fitting that label. It can also reuse a single
  font run that covers the whole label with one grapheme per code point. Studio still shapes each
  size. The next layout looks up fonts afresh, including any that have just arrived. Compare with
  `RENIUM_ENGINE_OFF=fit-runs` for the run alone or `RENIUM_ENGINE_OFF=fit-font` for both.
- When one UI update lays out hundreds of text runs, headless Studio can reuse the glyphs
  and positions of short left-to-right runs with the same text, surrounding characters,
  resolved font, size and shaping options. The
  results expire when the font is released or that update ends. Set `RENIUM_ENGINE_OFF=shaping` to compare.
- The engine leaves out the guided tour and Luau for editing tools such as animation
  and audio. The service script loaded in each VM drops from 943 to 504 kB. In two runs of an empty
  place under Wine, the Edit VM reported 1,427 and 2,095 KiB with `gcinfo()`, down from 2,800 and 2,801.
- Each `run` carries a unique reply id. The engine skips the command echo and keeps its bytecode out
  of the game script cache. Five seconds after 256 client calls with 192 KiB literals in a solo test
  under Wine, private memory was 4 MB above its warm starting point, down from 47 MB.
- The engine's profiler writes the names of a test's start and stop although nothing of it is switched
  on, and every thread that writes one keeps 8 MB for it. They are left out while the profiler is off.
- Where Mesa draws with the processor, the engine gets no times of the graphics card: Mesa answers for
  them on the thread that asks while its own is drawing, and then the answer never came or the engine
  was gone without a line in its log. With a card a time that is not there after a second is given up.
- Where the processor draws, a frame that nobody will see, because a picture still waits for a file,
  leaves out what would go into the picture itself. Shadows, reflections and clothes are made: they stay.
- Nothing of it is shown, so the engine gets an object of ours where it asks for a swap chain. Windows has
  none for a program without a desktop, such as one started over SSH or by a service.
- Server and client processes of a test inherit the mode through `RENIUM_HEADLESS=<w>x<h>`.
- The normal app can use such an engine too: with `RENIUM_HEADLESS` set, the renderer exists only
  while the viewport is on view, and is released five seconds after a script tab covers it.

`RENIUM_HEADLESS_KEEP_VIEW=1` keeps the renderer and only leaves out the drawing, to measure the two
savings apart.

## How a test behaves

Compared by one probe place in normal Studio, the normal app and this mode.

| | Without a renderer |
|---|---|
| Heartbeat, Stepped, PreSimulation, PostSimulation, PreAnimation | 60 a second, as in the others |
| PreRender, RenderStepped, BindToRenderStep, camera scripts | 60 a second, in every client of a server test too; the camera follows the character |
| Walking, jumping, tweens, animations, sound, `task.wait`, remote events | The same results and timing as in the others |
| Physics | Steps at 240 a second as in the others, with the same results as normal Studio (below) |
| UI layout, text size, ScrollingFrame, UIListLayout, billboard size | Computed; they follow the size given with `--size`, on a screen at 100 %. Studio measures text for the screen it is on: at 125 % the same texts are up to 4 % narrower there |
| `GuiService.ViewportDisplaySize` | As in Studio with a viewport of the size given: it goes by the millimetres that size takes up on the screen, also for a simulated device. A picture does not change it |
| `IsLoaded` of images on the screen | Follows changes of image. Studio's bundled sounds and fonts stay unloaded. For a web address the download can succeed even if its contents are no image. A decal's number in place of its image's loads in neither |
| `IsLoaded` of images in the world, `CaptureScreenshot`, `TakeScreenshotCaptureAsync` | Come, with a renderer for as long as a script waits |
| `CaptureService:StartVideoCaptureAsync` | Starts a renderer so Studio can check recording support. With software rendering under Wine, both Studios returned `NoDeviceSupport` in Edit and on the Solo client. |
| Particles, also those of the interface, trails, explosions, fire, smoke, sparkles | In a picture as in Studio, however long nothing was drawn before it, and in a recording also where the computer draws only a few frames a second: there Studio itself slows particles and trails down |
| `VideoFrame` | Loads, plays and ends, with its events and `TimePosition` |
| `PreloadAsync`, asset status | Checks the result for each requested type. An image asset ID passed as text can fail even when the same image loads on a label. On a test's server images never answer, as in Studio. A broken number warns with `ContentId: … failed due to: …`. That warning for an image on the screen comes with the first picture that shows it. There ordinary Studio does not return from it while the client is on view |
| `UserInputService.WindowFocused` | Comes in each client just after its character, as in Studio. On Windows and Linux, clicking between a plugin panel and the view can move the focus again |
| Streaming | Streams in and out as in the others |
| A server with clients | Each in a process of its own, as in Studio: remotes, replication, a picture or a script from any of them |
| Teleports between places in one experience | A Solo test of a published place follows the player to the destination. Studio supplies teleport data and fires `OnTeleport`. During the move, `status` shows `Starting` (on Mac, `Stopping` first). New requests wait for the destination. Code interrupted in the old place returns `the player went to another place before this was done`. A `wait` with `until` continues in the new place. `stop` returns to the original editor. Studio refuses teleports in tests with separate clients. |
| Tests by script (`StudioTestService`) | As in Studio. Where a game's script calls `EndTest` at once, also in a `play`, ordinary Studio can end itself; here the test gives its value. It waits for Studio's own start to get through. In a test that the first lines of a server's script end, ordinary Studio has no player at all; here one comes, but without Roblox's interface (menu, chat, player list), which would only make the test longer. A test ended any later has it, as in Studio |
| VR | On while a headset is simulated (`StudioDeviceSimulatorService:SetDeviceAsync("meta_quest_3")` before the test), with the values, parts and events of ordinary Studio. Its controllers and hands come with `input`. A real headset on the computer is not used |
| `Stats` of the renderer | Zero. `FrameRateManager` is there while the renderer is. A counter of it that a script holds for longer, as the game menu does, keeps its last number |

## Measured

Summing the memory of several headless Studios can count shared pages many times. In a place with 62,000 instances and four players,
summing the Linux processes' resident memory gave 3,979 MiB. Charging each process its share of each page gave
2,543 MiB. The figures below are for the engines alone, 30 seconds after the last editor or player was ready.
The first three rows are editors alone. Each test includes one editor, a server and one process per player.

| Together, in MiB | Windows private bytes | Linux anonymous plus swap | Linux proportional including swap |
|---|---:|---:|---:|
| Four empty places | 430 | 349 | 450 |
| Four copies of a place with 62,000 instances | 1,570 | 1,428 | 1,596 |
| Four different games | 1,321 | 1,188 | 1,334 |
| Empty place, four players | 1,516 | 1,304 | 1,580 |
| Empty place, eight players | 2,808 | 2,432 | 2,675 |
| 62,000 instances, four players | 2,691 | 2,405 | 2,543 |

One run each on Studio 7511605. Linux under Wine
reports the last two columns as RssAnon + VmSwap and Pss + SwapPss. The latter includes a share of mapped files.
On Windows the four extra players in the empty place added 1,292 MiB, including 40 MiB of growth in the server.

Of the private memory on Windows, about 149 MiB in the four copies of one place matched data already in another
editor, against 23 MiB for the four different games. We compared whole 4 KiB pages, leaving out empty pages and
repeats within one process. Two matching pages may still need separate copies when the engine writes to them.

On Windows and Linux the server can reuse Edit's script text. The server and players can also share collision
hulls and decoded sounds with Edit. Each engine still builds the shapes and decodes the sounds. It compares
every byte before sharing storage. If a player changes a loop point, it gets its own copy of any page it writes.

In one place with many unions, we measured the additional saving from sharing the expanded hull points and
packing script text into 1 MiB batches. With two players, Windows private bytes for the four engines fell
from 2,739.4 to 2,644.5 MiB 11 seconds after Play returned, averaged over two starts per build. Under Wine,
Pss + SwapPss fell from 2,852.8 to 2,794.4 MiB at 10 seconds, averaged over eight starts per build. In three
other places at 8 seconds under Wine, the changes were −8.2, −2.3 and +0.2 MiB over four starts per build.

On Studio 7511608 we opened Game A, Game B, Game C and Game D in separate editors.
We left out Game C in the three-project run to fit twelve engines with two players per game.
These are engine totals from one run per system, ten seconds after the last Open or Play returned.

| Projects running together, in MiB | Windows private bytes | Linux anonymous plus swap | Linux proportional including swap |
|---|---:|---:|---:|
| Four editors | 1,116 | 990 | 1,346 |
| Four Solo tests | 4,070 | 3,336 | 4,266 |
| Three editors | 997 | 889 | 1,221 |
| Three Solo tests | 3,681 | 3,015 | 3,894 |
| Three tests with two players each | 6,812 | 5,383 | 6,677 |

Studio can clear a 240 MiB texture for local shadows and never draw to it or read it. On software renderers,
Rodium keeps the clear color until the first draw or read, then creates the full texture. The scene
still draws and reports its triangle and draw call counts. The table measures this change alone. Before
it, the last row took 7,220 MiB of private memory on Windows and 7,143 MiB proportional on Linux. Asset
downloads varied between runs.

With only Game D open, Linux proportional memory at ten seconds fell from 1,519 to 1,258 MiB in Solo
and from 3,027 to 2,561 MiB with two players, averaged over two runs per build. Rodium also defers a
33 MiB texture used with the atlas. In two more comparisons, one in each order, this reduced the shared
memory portion of Linux PSS by a further 36 MiB in Solo and 65 MiB with two players.

Each texture is created once per renderer when needed. In an Edit scene with three point lights under
Wine, switching from quality level 1 to 21 with both textures deferred took a median 147 ms for the
first picture with shadows, up from 80 ms. Medians for later pictures were 61 and 66 ms.

Rodium also defers the 3072 × 2176 local shadow atlas (51 MiB). In one place on Linux, median
shared memory during four 270-frame recordings in Play fell from 306 to 179 MiB. Recording
960 × 640 at 30 fps took 10.29 and 10.19 seconds on average. In two 180-frame recordings
after returning to Edit, the median rose from 320 to 335 MiB. These are `Pss_Shmem` readings
from the engine's `/proc/PID/smaps_rollup`. They fall outside the `private_mb` shown by `status`.
Set `RENIUM_ENGINE_OFF=shadow-atlas` to allocate the textures at creation again.

On the Windows and Linux software renderers, Studio uploads changed rows of its glyph atlases
directly from the pixels it already holds. This saves two staging textures per atlas, 24 MiB
in all. After 24 pictures of changing text, Windows private memory averaged 615 MiB with staging
and 595 MiB without it. The shared memory portion of Linux PSS went from 137 to 113 MiB.
Each comparison used two runs per setting. Set `RENIUM_ENGINE_OFF=atlas-upload` to use staging.

Studio can also upload a dynamic image directly, reusing one buffer when it needs to repack a
rectangle. This saves two staging textures per image. With four changing `EditableImage` objects
and 48 pictures, the shared memory portion of Linux PSS averaged 131 MiB with staging and 120 MiB
without it. Median capture time stayed at 61 ms for both full and partial updates. Set
`RENIUM_ENGINE_OFF=dynamic-upload` to use staging.

Quick builds, small probe place, one or two runs each. Private bytes / working set / dedicated GPU
memory in MB. The normal app's own window adds about 97 / 104 / 55 to its row.

| | Edit | Play |
|---|---|---|
| Normal Studio | 2,710 / 1,945 / 524 | 3,372 / 2,510 / 568 |
| Normal app, engine process | 731 / 546 / 155 | 1,673 / 1,172 / 450 |
| Rodium | 302 / 363 / 0 | 904 / 946 / 0 |
| Rodium, renderer in use | 1,055 / 776 / 159 | 1,457 / 1,171 / 236 |
| Rodium, renderer released again | 592 / 618 / 11 | |

The last rows above are from before the script analysis went. What each saving brings by itself, in a place with
300 parts, terrain, water, a walking figure and an interface, on Linux under Wine without a graphics card: the engine's own memory
in MB, without the 224 MB of the program's image that engines share, with one saving switched off at a time.
Two or three runs, which agree within 5 MB but for the profiler's names, where both are given:

| Switched off | Edit | Play | 10 s after Stop |
|---|---|---|---|
| Nothing | 196 | 663 | 283 |
| No renderer (`RENIUM_HEADLESS_KEEP_VIEW=1`: it is there and does not draw) | +80 | +84 | +78 |
| Defer the language service (`language-service`) | +77 | +158 | +43 |
| Studio's scripts for a test not kept ready (`patch-preload`) | +194 | -40 | +155 |
| No names from the profiler (`profiler-labels`) | +1 | +38, +56 | +46, +67 |
| Memory given back at rest (`trim`) | +18 | +4 | +54 |
| No steps while nothing is pending (`idle-gate`) | +31, 6 % of a core | 0 | +376, 9 % of a core |
| No timers at rest (`thread-park,fast-timers`) | 3 % of a core | 0 | 0 |
| All that can be (`RENIUM_ENGINE_OFF=all`) | +284, 7 to 9 % of a core | +169 | +325, 8 % of a core |

The names are those of `RENIUM_ENGINE_OFF`. Without `mimalloc` Play takes 17 MB less; `lazy-stacks`, `fonts`,
`crash-timers` and what is like them changed nothing measurable in this test. These measurements predate
returning unused pages during Play. After a Stop the engine takes 1 to 4 % of
a core for a minute and then nothing.

Plugins cost what they do themselves: with Rojo in it the engine takes 45 MB more in Edit, with five plugins 65 MB, and
their own timers 7 and 13 % of a core at rest. Without a plugin nothing is added.

A plugin that listens to `Heartbeat`, `PreRender` or `RenderStepped` gets 60 steps a second in Edit also while nothing happens,
as in Studio. Those are short steps: they tell the listeners the time and leave the rest of the engine alone. With
`RENIUM_ENGINE_OFF=light-steps` such steps get rarer instead the longer nothing happens, down to one in half a minute, which
saves processor time for somebody who runs very many Studios with several plugins. Timers, tweens and requests are the same
in both. The shipped build on Windows Server 2025, 20 s at rest from 14 s after opening, two runs in turns, % of one core:

| Plugins | Every step | `light-steps` off |
|---|---|---|
| none | 1.2, 1.5 | 1.2, 1.3 |
| rbx's | 7.7, 8.4 | 6.0, 7.4 |
| one that only listens | 6.8, 8.1 | 2.8, 3.7 |
| five (with Rojo and Tag Editor) | 10.8, 11.8 | 2.7, 4.6 |

The steps take 0 to 5 MB of memory. Under Wine on Linux the engine took 9.9 % with rbx's plugin and 12.2 % with the five.
On an M1 Pro, which has the steps but not the switch, it took 2.5 to 3.9 % without a listener and 4.5 to 5.4 % with one.

With rbx's plugin in it the engine takes 44 MB more in Edit, 75 MB in Play and 46 MB after Stop. With rbx
connected it takes about 2 % of a core in the first minute at rest and less later, also on a busy machine; without rbx's plugin 1 %, then
0.6. An older rbx asks the engine three times a second after a push whether it is still there, which took about 10 % more.
Beside a test with a server and players in processes of their own the edited place rests as well: 0.6 % of a core on the
rented Linux machine instead of 23 to 29, with rbx's plugin 7 instead of 22 to 28.

One engine for many tests, own memory in MB: 100 Play tests in a row that end themselves at once take 422 in the first ten
and 454 in the last ten. A minute after the last it is 247, against 197 before the first.
Closing and opening the place gives that back too, in about four seconds. `docs/polish/working-day.md` says what is given
back between tests.

The engine releases its graphics device with the renderer. In an earlier software rendering test about
100 MB of private memory stayed after the first picture and 220 MB after twelve with a new renderer
each. The last five added 25 MB in total. Closing and reopening the place freed that memory.
The table shows an older result of 290 MB. Allow time after the release when measuring. On Windows Server
private memory fell by about 215 MiB between ten and fifteen seconds after a capture.

Starting a separate server ends the wait after Edit's last picture. A picture or recording
in progress continues. With a 640×360 picture of grass terrain, a 90-second `linger` and two
players, this cut Edit's private memory on Windows Server from 639 to 167 MiB. On Linux
anonymous memory plus swap fell from 221 to 129 MiB. Play took about the same time.
Asking for another picture of Edit two seconds into the test cost 1.17 s instead of 0.13 s
on Windows and 0.45 s instead of 0.03 to 0.27 s on Linux. That first picture starts the
renderer again. The server and players have their own renderers.

- Open: 1.9 to 3.6 s. Normal Studio: 3.9 to 5.4 s. Both wait for Roblox's settings and for the sign-in from the
  network first, so a slow connection adds its delay; without an answer in 180 s `open` fails.
- Edit at rest: 0.5 to 3 % of one core without plugins that listen to every step. Play: 14 to 32 %.
- First picture where the processor draws: 1.2 to 3 s, most of it loading textures and meshes. Next ones
  while the renderer is there: 0.1 to 0.3 s, also right after the camera moved; with a graphics card 0.05 s.

On Windows Server 2025 with the Microsoft Basic Render Driver, four small places took 184 to 189 MiB
in Edit. With the renderer still there after a 1280×720 picture they took 535 MiB with soft lighting,
817 with realistic lighting, shadows and sky, 762 with grass terrain under soft lighting, and 1,055
with both. The realistic scene used a 240 MiB render target even at this size. In Solo the last place
took 513 MiB before a picture, 1,434 after it and 1,488 after a 24-frame recording. These are private
process sizes with software rendering, before the change to how the picture is saved. The writer now
converts each frame to RGB in its original buffer. On this machine that saved a second allocation of
5.9 MiB per frame being encoded at 1920×1080 and 23.7 MiB at 3840×2160.

## Physics against normal Studio

The [physics suite](../src/crates/renium-headless/tests/physics) builds 142 small stages in one place: every part shape, meshes and unions,
towers and piles, materials, collision settings, all constraints and movers, old joints and body movers, terrain and
water, explosions, a car, queries, and 26 stages with R6 and R15 characters. Every body is recorded with all its bits
by the number of physics steps, for 20 seconds. Normal Studio (0.751.0.7511598) and headless ran the same file; in the
rows about the last bit on the same machine, in the last two rows on two.

| Place | Result | Recordings |
|---|---|---|
| Equal frames¹, all 142 stages | **141 the same to the last bit** in the closest pair, over 4,144 steps; all but `hills`. Studio's own two recordings agree in 139 | Studio 2, headless 5 |
| The same for 10 seconds with the builds of 28 December (0.751.0.7511605, native Windows, EPYC 7B13) | **141 the same to the last bit**, all but `hills`, and so are the masses. `water` came out in two ways, on both sides | Studio 5, headless 3 |
| Equal frames, 28 stages: characters, tower | 28 of 28 the same to the last bit | Studio 2, headless 2 |
| `Fixed` steps, free frames | 114 the same to the last bit; the other 28 below | Studio 1, headless 1 |
| Default steps, free frames | No two runs agree, so each stage ran 16 times on both sides: the spread of the results differs in 0 of 142 | Studio 2, headless 2 |
| Server with two clients | Ownership, throws, handovers, characters, delays: no difference but the frame rate below | Studio 2, headless 3 |

¹ `physics.py place --equal`: `Workspace.UseFixedSimulation` and what it needs. Every frame is a whole number of four
steps. Masses, centres of mass, inertias and materials are the same everywhere.

**Stages with more than one result.** With equal frames seven stages come out in one of a few ways, in normal Studio
too. Several of them change together from one run to the next, so one thing decides, set anew at each start; probably
the order in which the engine takes its bodies. It is not the release step nor the lengths of the frames. The app does
the same: on a second machine the rarer results came in 3 of its 6 recordings and in 1 of 9 of headless. Rodium has
given Studio's own result in every one of them but `hills`; the others it gave did not show in Studio's two recordings.

| Stage | Parts from step | How far apart | Seen |
|---|---|---|---|
| `tower` | 1,792 | 1.4 studs, another way to fall | Two results; Studio gave one here and the other in the smaller place, headless both |
| `R15 dies` | 264 | 0.07 studs | Studio 1 result, headless the same in 3 of 4, another in 1 |
| `far 100000` | 252 | 0.000003 studs, 0.001 rad | Studio 1 result, headless the same in 1 of 4 |
| `far 1000000` | 252 | 0.00001 studs in y; x and z, which have steps of 0.06 studs there, are the same to the last bit | Studio 2 results, headless one of them and new ones again and again |
| `water` | 196 | 0.000001 studs | Studio 1 result, headless the same in 2 of 4 |
| `hills` | 176 | 0.03 studs, seldom 0.9 | Another result in every recording, Studio's too |
| `ControllerManager` | 28 | up to 5,600 studs | Follows the frames; Studio 2 results, headless one of them and one more |

**Free frames.** Of the 28 stages that differ there, 26 follow the frames, and no two headless runs agree in them
either: the characters, `Motor`, `Motor6D`, `ControllerManager`, `wall and ball`. The 27th is `hills`. The last one,
`massless and root priority`, was a real difference and is none any more: when two welded parts are let go one after the
other, their rotation differed in the last digit (0.00000003 rad). Studio's renderer reads the place of a part it shows at
that moment, and the engine then works the place out from the part joined to it; without a renderer it did so later.
Rodium now reads it at the same moments, for the same parts; the parts of characters are not among them, the renderer
reads those later. 59 such pairs in Run (shapes, materials, meshes, inside characters, new ones and old ones) are the same
to the last bit with Studio's renderer drawing and without it, and so are 27 of them in a Solo test, on its server while the
client is on view and on the client. Without this 21 of those 27 differ in Run.

**Server with two clients.** Middle values of 15-second turns, normal Studio / headless: server 59.9 / 58.7 frames and
1.00 / 1.00 simulated seconds a second, ping 4.9 / 4.6 ms, a character seen by the server 196 / 204 ms and by the
other client 234 / 270 ms late, a falling part seen by a client 197 / 199 ms late. The one difference is meant: Studio
slows the client without the focus to 15 frames a second, headless does not.

**The last digits can depend on the machine.** The same headless program gave other last digits on another processor in
about 30 stages, with the same maths library and without AVX-512. A Threadripper 9960X and a Threadripper PRO 7995WX agree in
all of them. Compare recordings from one machine, or from such a pair.

Windows and Linux agree in all stages but `hills` on processors of the same kind (EPYC 7B13 and 7J13), since the Linux package has
the maths functions of Windows ([linux.md](linux.md)). With Wine's own functions 14 of the stages came out differently.

To repeat a test bit by bit, use the `Fixed` stepping method, and equal frames when it has characters.

`python check.py HEADLESS.EXE BUNDLE` repeats the first row against a stored reference in half a minute, for every
release. All stages have to be the same to the last bit but two: `hills` is left out, and `far 1000000` is judged by place, y
within the 0.00001 studs above. A stage may come out in any way the reference knows. On the PRO 7995WX, 14 tests on 13 fresh
engines, 9 of them with every change of ours switched off, gave nothing the reference did not have.

`python tests/requests.py HEADLESS.EXE BUNDLE` is the same for the requests above: each with each of its parameters, and
what came of it is looked up. A request or parameter the program offers and the check does not use fails it.

The reference names the processors it holds for: the two Threadrippers, and EPYC 7B13 and 7J13, learned from 14 tries on
Linux, three on native Windows and five recordings of normal Studio there. On another one the check compares all the same, and when that differs, it
ends with 9 instead of a failure and leaves `learned.json`. Collect about ten of these from a build that passed on a
processor with a reference, then `check.py learn LEARNED.json...`. The check retries when a frame is late or when
no frame ends at either step 1152 or step 2304, leaving no position to compare for `far 1000000`.
Record normal Studio by playing the place made with `physics.py place`; its Output holds the recording, and
`physics.py read` takes it out of the log.

**Streaming.** `tests/physics/stream.py place` makes a place with 4,096 plates and 32 models of every streaming mode,
in which the player is moved by a timetable. Two seconds after each jump the client has the same plates, the same
nearest hole and the same models, whole and in part, in normal Studio and headless: with radii of 128 and 512 studs, and
with those Studio gives a new place. During a ride at 300 studs a second they differ by one row of plates; normal
Studio had 11 frames a second there, headless 55, both without a graphics card.

**Far figures.** 10 figures between 5 and 900 studs away, in view and behind the camera, then a crowd of 240: normal
Studio and headless animate every one of them in every frame, with each `ClientAnimatorThrottling` mode.

**More clients.** With 4 and with 8 clients the server and every client run at 59 frames and 1.00 simulated seconds a
second, and a falling part is at the same height for all. A client takes 570 to 600 MB and half a core, the server 440.

On Linux with 61 processors and 197 GiB of RAM, 50 clients in a small place took 17 seconds to start.
The 52 processes together used 14.5 GiB of private memory. In a larger game that took 82 seconds
and 37 GiB. In both tests all 50 players sent a RemoteEvent to the server and all 51 children exited
after Stop. The place and its scripts make a large difference to how many players a computer can run.

With 100 players racing on an obstacle course on Linux, Wine used to limit the 102 processes to the first
64 of 122 logical processors. The median event delay was about 80 ms and the slowest event
took 3.2 seconds. With all 122 available on the same machine, the median was about 45 ms. The slowest
event took 150 ms without recording and 530 ms while recording. The processes used 32.8 GiB of RAM
counting shared pages proportionally. In both tests every player received all 80 RemoteEvents and 80
attribute updates in order. After `stop`, all 101 child processes exited and the edited place was still open.

Even with all 122 processors available, the server managed only about 18 heartbeats a second when
all the clients competed with it. With the launcher distributing the clients, the same race gave
about 57 server heartbeats a second, and 56 while recording one player. Server physics ran at 60 Hz.
The median event delay was about 30 ms. The slowest event took 100 ms without recording and 380 ms
while recording. All 100 players moved and received all 100 events and 100 attribute updates in order.
Fewer processors can mean slower clients.

On Windows Server 2025 with 64 logical processors, all 100 players moved and received 180
events and 180 attribute updates each in order. In a warm run, median
event delay was 38 to 40 ms per round. The slowest event took 248 ms without recording and
549 ms while recording. After rebooting the same guest with its disk served over the network,
one event took 10.3 seconds during the first recording. Four replies arrived after that round's check.

**Starting a server with clients.** On Windows and Wine the server starts while Edit saves the test place.
It waits for Studio's command before connecting plugins to Edit and opening the copy. If preparation
cannot find the plugin router or `RENIUM_ENGINE_OFF=server-boot` is set, the server starts after the save.
The temporary server file and headless recovery copies use Zstd level 1.
Set `RENIUM_ENGINE_OFF=server-copy` to keep Studio's level 9 for the server file.
When the preparer recognizes the column writers, the headless editor writes numeric columns directly into the space
Studio reserved in recovery and server copies. While encoding terrain it can count a whole
row of matching cells at once. Set `RENIUM_ENGINE_OFF=place-numbers,terrain-write` to use
Studio's byte and cell loops.
On the same two releases the server uses the fixed interface offsets of common parts, welds
and models while attaching descendants. Other types use Studio's runtime type checks.
Set `RENIUM_ENGINE_OFF=instance-casts` to use those checks for every instance.
Studio also passes zero elapsed time to its allocation and free counters on these releases.
Set `RENIUM_ENGINE_OFF=allocation-time` to repeat the conversion of zero to nanoseconds.
On Studio 7511605 the headless editor, test server and players each check CPU features for Zstd
once. Set `RENIUM_ENGINE_OFF=zstd-cpu` to repeat the check for each file chunk, join data block
and player cache write.
The clients load alongside the server and each waits for Studio's own command to join.
The server reads Studio's bundled scripts once it has set up the plugin connection, and each
client reads its own copy while waiting. Set `RENIUM_ENGINE_OFF=server-patch` or `player-patch`
to delay the respective read until Studio asks for the scripts.
At the first invitation, the server shares the scripts it has compiled in one read-only memory
mapping. Each preloaded client reuses bytecode only if the script text, compiler settings and
Studio release match. It releases the mapping when the place loads. Set
`RENIUM_ENGINE_OFF=player-bytecode` to compile those scripts separately in each client.
All preloaded players read Studio's join cache. Only the first updates it, so they do not
compete to write the same shared strings. Preloaded players and the headless editor, where
Solo runs, keep entries up to 96 KiB in Studio's SQLite cache to avoid hundreds of separate
file writes on the first join. Set `RENIUM_ENGINE_OFF=join-cache`
to keep Studio's current size limit and let every player update the cache.
Previously the first command let every player join,
so a game could see the fourth player before Studio had even asked for the second. The actual intervals vary
with loading time. A server that loads characters itself can miss joins if it waits until after
`LoadCharacterAsync` to connect its `PlayerAdded` handler.

On Windows Server we timed a small place from the request until every camera followed its character.
We tried both orders with and without preloading. Times are in seconds.

| Clients | Preloaded | Started on request (`RENIUM_ENGINE_OFF=players`) |
|---|---|---|
| 2 | 6.1 and 7.4 | 8.4 and 8.7 |
| 4 | 9.3 and 9.7 | 9.7 and 10.3 |
| 8 | 15.7 and 14.8 | 13.9 and 15.1 |

**Slow opens.** With nearly all the CPU in use on Windows Server, three opens took 32.6, 35.9 and
63.6 s. They waited 15.0, 15.9 and 32.4 s for the shared sign-in. Studio had already taken 16 to 22 s
to reach that wait. In `--trace`, look for `signin: Acquired (waited … ms)`. After one second the
trace also says `another window signs in, waiting`. Studio used to leave the queue to report that
delay, which could let a later arrival go first. It now stays in the queue.

**A place of 90,000 instances.** 78,000 parts, terrain, 340 scripts, 3,000 loose boxes and 40 figures that walk.
On a machine with 192 processors and no graphics card, headless opened it in 3 s and started Play in 5 s.
It took 660 MB in Edit and 1.7 GB in Play with server and client. Normal Studio took 3.4 GB and 4.1 to 4.8 GB.
The game kept real time at 30 to 55 steps a second at a load of 50. At 125 the server fell to half of real time.
Normal Studio, drawing with the processor, got 0.4 to 6 steps a second at 160.

On an M1 Pro, headless opened a generated place of 90,624 instances with 512 scripts in 3.8 s. Three times it started
Solo Play in 4 to 6 s, and the player stood after 5 to 8 s. It took 600 MB in Edit and 1.7 GB in Play. Six seconds
after Stop it was at 1.0 GB, after a test with a picture, and at 660 MB after the next one.

On a busier host under Wine, the December 25 and 27 builds took turns opening the same generated file on
the same 16 processors. In four fresh processes each, median Open took 6.55 and 6.98 s and Solo Play took
14.66 and 15.00 s respectively. All eight players reached the ground with the game's HUD in `PlayerGui`.

On Windows Server, private memory started at 671 MiB in Edit. Stop returned while Studio was still freeing the
test's two copies of the place. After the first Stop, memory fell from 1,662 MiB to 695 MiB in six seconds.
Six seconds after each of five stops it was between 693 and 699 MiB.

Under Wine we measured private memory 16 seconds after Stop. The same place started at 681 MiB in Edit,
reached 727 MiB after one Solo test and held 742, 744 and 742 MiB after tests 8, 12 and 16. A second place
with 61,440 parts and 42 million terrain cells started at 911 MiB and held 960, 968 and 968 MiB after
tests 1, 4 and 9. Each place ran in one process. Both kept the edits when saved and reopened in a new one.

## Compared with the normal app

**Pictures.** The same view in Edit at 1645 x 746: 83 % of the pixels identical, 99.4 % within 2 of 255
levels. 5,692 pixels differ by more than 8: the orientation cube in the corner, and reflections in glass.

**Recording.** 60 pictures at 15 a second of a moving block: it is in all 60, always further on.

**Memory and processor.** The place of the savings above, on a machine without a graphics card, where the processor draws
as well. Own memory in MB; processor in percent of one core, with the threads that draw / without them:

| | Edit | Play | After Stop | Steps a second in Play |
|---|---|---|---|---|
| Rodium | 196; 0 / 0 | 663; 0 / 20 to 35 | 283; 0 / 3 | 60 |
| Normal Studio | 2,388; 459 / 82 | 3,064; 611 / 91 | 2,741; 660 / 79 | 30 |
