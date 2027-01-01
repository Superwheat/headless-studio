# Rodium on the Mac

Tested on an M1 Pro with macOS 26.5.2 and Studio 0.751.0.7511598, 0.751.0.7511605 and 0.751.0.7511608.
On macOS 15.8.3 it was installed on a Mac of GitHub's with 3 processors, 7 GB and no Studio, in 59 seconds, and Studio
started there up to the request to sign in. No place was opened there. macOS 14 and older are untried.
The Mac package includes the compiled adapters and a private Python runtime for preparation.
You can use it without Xcode, Python or an existing copy of Studio. Preparation checks for Studio
in `/Applications` and finds the locations the adapter uses in that build. Without Studio, or when
the adapter lacks something in it, preparation loads the Studio named in `studio.txt` from Roblox and
checks its signature. A download that is cut goes on where it was, for up to ten minutes without a
connection. After opening a place the driver checks for a newer Studio in the background.
It prepares that copy beside the running one and tries opening a place before switching
([updates.md](updates.md#when-roblox-brings-out-a-new-studio)).

## Installing it

The [installer](../README.md#install) unpacks `rodium-macos-arm64.tar.gz` and runs the program in it with
`--install`, which makes `~/.rodium`. You can do the same by hand:

```sh
curl -fLO https://github.com/Superwheat/rodium/releases/latest/download/rodium-macos-arm64.tar.gz
tar -xzf rodium-macos-arm64.tar.gz
./rodium/rodium --install
```

Without `--install` the first `open`, `--try` or `--sign-in` of the unpacked program does it. Two simultaneous starts
share one installation. A newer archive installs over an older one in the same way: your sign-in stays, and open places
continue in their engine. You can delete the unpacked folder afterwards.

An archive that a browser loaded is blocked by macOS, because the program has no signature from Apple. Load it with
`curl` as above, or run `xattr -dr com.apple.quarantine rodium` on the unpacked folder first. Below, `$bundle` is the installed folder:

```sh
bundle="$HOME/.rodium"
```

For a separate installation use `bash rodium/prepare.sh NEW_FOLDER`.
Choose a new directory on the same APFS volume as Studio. An optional second argument
names another installed Studio. Without arguments the script does the same as `--install`.

For all build and test commands, run `cd src` from the repository root first.
To build the archive on Apple silicon, run `bash mac/headless/package.sh`
with Rust, the Xcode command line tools and Studio installed. Pass the path to `RobloxStudio.app`
if it is outside `/Applications`. It supplies Qt for linking. The build downloads and checks a
pinned [standalone Python](https://github.com/astral-sh/python-build-standalone) or takes the
same archive from `RENIUM_PYTHON_ARCHIVE`. Only the preparation tools, Renium and the runtime
go into the archive under `target/release`. `BUILD=N` gives it the number of a release, without which it never
looks for a newer one. To work from source directly,
run these commands from [`src`](../src).

```sh
bundle="$HOME/rodium-dev"
bash mac/headless/prepare.sh "$bundle"
cp target/release/renium-headless "$bundle/rodium"
```

Keep the directory private. It contains a locally signed copy, a separate Studio home and its
own sign-in. The launcher uses Qt offscreen. Its sandbox denies access to WindowServer, the
login keychain, the user's other files under their home directory and writes outside the bundle.
The host copies local places and requested plugins into a fresh session directory. The installed
Studio and its sign-in are left alone. Metal keeps compiled shaders in the private Studio
home's `Library/Caches` so later sessions can reuse them.

**First sign-in** needs a browser on the Mac. Run the first command and follow the
Roblox prompt. The package uses [Apple's web authentication session](https://developer.apple.com/documentation/authenticationservices/aswebauthenticationsession)
to return to the waiting process. It leaves the installed Studio's URL associations alone.

```sh
"$bundle/rodium" --sign-in
"$bundle/rodium" --try
```

Subsequent runs use the saved session. To supply your own browser, or for a direct
source build, set `RENIUM_BROWSER` to a program that reads one HTTPS URL from stdin,
lets the user approve Studio's sign-in, then writes the resulting `roblox-studio-auth:`
callback URL and a newline to stdout without opening Studio. Keep both lines out of
arguments and logs.

The request tests in a checkout need Python 3 and Pillow. Run them with
`python3 crates/renium-headless/tests/requests.py "$bundle/rodium" "$bundle"`.

Before it starts Studio, the driver looks for a way to `apis.roblox.com` (`mac_way.rs`), so that Studio
doesn't try to renew its sign-in offline. It connects to TCP port 443, or asks through the environment's proxy
for a page that isn't there, and sends no account data. While no answer comes, it tries again beside the first
connection every second, since some new connections to Roblox get none. Without a proxy in the environment it also
tries the one in macOS's settings, and names that to Studio in `https_proxy` when nothing else leads to Roblox.
All this overlaps with local setup and goes on until the `timeout` of `open`.

Studio's requests wait for a lost connection by the rules in `hold.h`, the same as on Windows and Linux.
[HEADLESS.md](HEADLESS.md#without-a-connection-on-a-bad-one-and-behind-a-proxy) says how long each does.
`sockets.h` decides when a connection counts as lost that nobody reports as dead. `hold.cpp` and `sockets.c`
in `mac/tests` check both without Studio, as part of `cargo test`.

To interrupt a running driver, use Ctrl+C or send SIGTERM to the driver. It lets startup
finish and asks Studio to close, with `--try` too. A listener uses its usual idle recovery for unsaved edits.
SIGTERM to the editor's own process makes it write the unsaved edits to its recovery copy and end. The driver
answers as after a crash, with the path of the copy. A server or client of a test ends at once.
During `--sign-in` you can cancel a pending browser prompt. If the browser helper closes its pipe
without returning a sign-in link, the driver reports the failure. Once the browser has answered,
the driver gives Studio up to 30 seconds to finish opening before shutting down.
If an `open` deadline expires during startup, the driver answers first and then gives Studio
up to 30 seconds from launch to accept the close request.

Keep `home` inside the bundle folder. A link pointing outside it puts the saved sign-in beyond
Studio's sandbox, and the launcher reports this before starting Studio.

**Several accounts.** `"$bundle/rodium" --add-account` signs in another one, in a private browser window, so that the
account you use in the browser does not get in the way. [HEADLESS.md](HEADLESS.md#several-accounts) says how to work with them. The first
account keeps its sign-in in `home/Library/HTTPStorages`. Each further one has a folder `home/accounts/NUMBER`, and a session that
works as this one finds it in that place (`mac_accounts.rs`). Cookies, their lock and the kept renewals are in it, so accounts
never see each other's. A file `account.json` beside them has the name and the number.

**One sign-in for many engines.** All engines of a private home share its sign-in: the sessions that
run beside each other, and the server and clients of a test. Roblox takes a token for a renewal only
once. macOS writes Studio's cookies to their file two seconds after a change, and a running program
does not read that file again, so a client that started within those two seconds, or an engine open
for longer than 14 minutes, renewed with a used token. Roblox refused it, and Studio then deleted the
sign-in and ended it at Roblox (28 December 2026, 02:29, a server with two clients). An engine that
closed right after a renewal lost the new one. `signin.m` reads the file for each look at the cookies and
has every change in it at once, under a lock that all engines take. Studio's own lock lets one engine
at a time renew, and that one finds out first whether another did. `prepare.sh` also takes away
Studio's sign-out after a failed login, and lets Studio wait 20 seconds instead of 3 for the new token.
In a version of Studio whose code it does not recognize, these last two stay as Roblox made them; the
saved cookies cannot be deleted there either.

**The end of a Studio in the middle of a renewal.** Studio sends its sign-in, Roblox uses it up and answers with the
next one. Whoever ended in that half second left all others with the used one (28 December 2026). So
Studio sends this one request to its driver (`startRequest` in `view.mm`), and the driver starts a `curl` that goes on
without either of them and keeps Roblox's answer in the folder `renewals` beside the cookies (`mac_renewals.rs`).
The driver's address has Roblox's name with a port of its own, which `getaddrinfo` in `studio.m` leads to this Mac:
Studio adds its `Authorization` only for that name, and Roblox gets the request as Studio wrote it.
A Studio that comes with a used sign-in gets the kept answer with its cookies, and Roblox is not asked again. The four newest stay, readable only by the
user, like the cookies beside them. A connection that gets no answer costs nothing, since the next one is
tried after a second; a request that has been sent is never sent twice, and its answer may take two minutes. When Roblox is busy (429), or does not answer at all, the
sign-in is still good, and `open` says "Roblox did not answer Studio's sign-in. It is still saved. Open again in a minute."
The driver's `curl` takes the same proxy as Studio, and Studio reaches the driver without one.

**A renewal that fails.** After any failed step of its login, even a 429, Studio by itself asks Roblox to cancel the saved
sign-in (`/oauth/v1/token/revoke`), and then the next Studio is signed out for good. `startRequest` sends that request
nowhere, except during `--sign-in`. A Studio renews only as it starts, when its token lasts for less than a minute. One that
stays open does not (0.751: the settings for it are there, but nothing reads them).

A successful renewal does not always mean Roblox accepts the saved user. If Studio reports a rejected
cookie and asks for a login page, `open` and `play` tell you to run `rodium --sign-in`.
They also do this when Roblox refuses the renewal or nobody is signed in. Outside `--sign-in`,
the adapter stops Studio's hidden login page from requesting quick sign-in codes.

**A test whose programs cannot sign in.** The server and the players of a test with several are Studios of their own and
sign in as they start. One that Roblox did not answer stood at Studio's sign-in page, which nobody sees: `play` and `stop`
ran out of time, and that session could play no more. Now `play` ends these programs and says what `open` says, and
the same session plays again as soon as Roblox answers. `stop` ends a server that never came, too.

Start `"$bundle/rodium"` for [JSON lines and
MCP](HEADLESS.md#use), or add `--listen FILE --idle 600` for a local port. An executable elsewhere
can take `--bundle "$bundle"`. Use `--plugin FILE` for each local plugin. The user's
own plugins load as in ordinary Studio, those in `~/Documents/Roblox/Plugins` or the folder that
Studio's settings name and those from the store, unless `--no-plugins` is given. They find
the settings they kept there, and what they save is there for ordinary Studio. For this the sandbox
opens two of the user's folders, `~/Library/Roblox/rbx-storage/p36` and
`~/Documents/Roblox/<user id>/InstalledPlugins`. `RENIUM_ISOLATE_DIR` names another folder with
`Plugins`, `rbx-storage` and `<user id>` for a test, and `none` leaves all of it out.
Each session has a link of its own to these settings, so tests with different folders can share a sign-in.
Studio's logs, recovery files and the breakpoints it keeps of each place belong to one session. The end
and the start of a session also remove the sockets and temporary files that ended processes left in the
shared `home/tmp`. If the driver dies, Studio tries to save
unsaved edits in the session's [recovery folder](HEADLESS.md#beside-other-studios-and-when-it-is-killed)
and writes `FILE.recovered`, the one file beside the port that the sandbox opens for it.
The next start removes abandoned sessions once Studio exits, except those with a recovery file.
If Studio ends by itself, its last recovery file is kept as for `--idle`. The sign-in and Studio's
other data stay in the private home.
Each session also has its own copy of `GlobalSettings_13.xml`, because that file names the folder of
local plugins. While it was shared, one session could save its folder there as another one started.
That Studio then opened its place without our plugin, and `open` ran into its time limit, 2 of 56
starts with three programs side by side. What Studio changes in the copy goes back when the session ends.
Use `--trace FILE` to append elapsed milliseconds, host and Studio PIDs, requests,
replies, local reconnections, Play transitions and idle changes. Script contents and results stay out of the trace.

To open a local place from a Renium project, use an `rbx` build with Mac headless support
(tested with `7bbc5b76e`, after 0.7.8). Set the program once per user.

```sh
rbx cfg set studioHeadlessProgram "$bundle/rodium" --scope user
rbx so Try.rbxl --headless
```

After `rbx sx --save`, `rbx ro` reopens the same place headlessly.
That build of `rbx` refuses `test --saves copy` on macOS. Without this option,
tests can change the place's saved data.

`rbx` supplies the plugin and passes its trusted arm64 companion library with
`--native-helper FILE`. The helper receives a private directory in `RENIUM_NATIVE_DIR`. The host exposes
that same path as `native_dir` in the listener file and in `status`, with the engine PID in
`status.processes[0].pid` while the place opens. When the path would leave too little room
for the socket name in the Mac's 104-byte field, the host uses a private, temporary symlink
to the session. Use `native_dir` as given. Move snapshots out before closing the session,
which removes the directory and any temporary link.

The Mac host accepts the [headless requests](HEADLESS.md), including `complete` in an open script.
Run starts a server, Solo adds one client. With `mode: "server"` and `clients: 2`,
Studio starts a separate server and two players. Use `on` to address `edit`, `server`,
`client1`, `client2` and so on, including for captures. Each process has its own PID and
memory figures in `status`. A plugin can also start a test. Studio's
[StudioTestService](https://create.roblox.com/docs/reference/engine/classes/StudioTestService)
reports the return to Edit. When a script starts Solo, requests to the test wait for
the client even if the server has already started. The client talks to Edit over
[PluginConnectionService](https://create.roblox.com/docs/reference/engine/classes/PluginConnectionService).

The local server already knows the number of players when it starts.
Their copies of Studio load alongside it. Each waits just before joining
for the server to send its launch arguments over a private socket. Studio
parses them as usual, including the ports and that player's emulator settings.
If the adapter can't locate that step or a player couldn't start early,
the server launches it itself.

While connecting to Edit, the server and each player ask Studio to read
`DataModelPatch.rbxm`, its built-in scripts. Studio checks the file as usual.
Only a request from the same loader with the same configuration can take
that copy. If the read fails, Studio reads the file again when it needs it.

In Edit, `prepare` starts this read early for Run and Solo. It also asks
Studio to compile place scripts without running them. Only the same source
and compiler options can reuse the result. Unused work expires after ten seconds.

For Run and Solo on a local file, Studio can write the test copy of Edit
while loading those scripts. Its usual writer runs with Edit locked on
the next heartbeat. If Edit changes again before Studio takes the copy,
Studio writes it again. Team Create keeps its own path.

On the M1 Pro with 7511605, ten starts with two players in the city test place took
2.45 to 2.64 seconds from `play` to its reply with the place already open. In Game A,
the median of ten starts was 3.63 seconds in Solo, 4.42 with two players and 5.08
with four. The tenth took 3.66, 4.40 and 5.25 seconds respectively. With the
processors busy, one four-player start took 10.20 seconds.

The players share one outstanding request
from Edit to the driver, leaving room for replies in Studio's HTTP pool.
Each player takes another command only after answering the previous one.
Before parallel startup, on the M1 Pro with 7511605 and a small place, eight players joined in 7.2
and 10.5 seconds in two runs. All eight returned distinct IDs in each run,
in 61 to 77 ms per command. With a separate request per player, asking the
second player for its ID timed out after five seconds in both trials.

The host enters `run` in Studio's command bar. It uses the same permissions as a command
typed there, including for `VirtualUser` recording. Studio asks a person first about a
command with something risky in it, such as a method of `HttpService`; here it just runs. In Solo it switches the view to the
requested side. A local plugin collects the results. What is printed comes from Studio's `LogService`
itself, as the Output window shows it: a plugin hears less of it, and nothing once a test closes
its plugins. When Studio asks about
script edits made during a test, `stop` discards them with a warning. Set
`keepScripts: true` to keep them in Edit.
Open script documents on the active side. The Solo client is active at first.
A command on the server doesn't hold the player's game up and sends it nothing. The next command on
the player's side gives its window the focus again, so the game gets one more `WindowFocused`.

If a message between the plugin and the host breaks off, the plugin sends it again, for about 6 seconds.
Each message has a number. The host answers one it already had with the same reply, so no result, click or
command gets lost and none counts twice.
If `run` times out before Studio receives the code, the host discards it.
Once the command bar has the code, a timeout stops the wait and the code can keep running.

In Solo, Edit can forward `stop` even while the player is still answering a command.
If Studio reports a script timeout on the player as the test stops, the player
limits subsequent script runs to 50 ms during shutdown. The server keeps its
normal time for `BindToClose`. On 7511605 we stopped a test after a read on a
looping client timed out. Shutdown took 18 and 28 seconds in two runs, down
from 48. The server completed its one-second save exactly once in each run.

On the M1 Pro we ran the [physics suite](../src/crates/renium-headless/tests/physics)
five times in headless and five times in a full copy of Studio 0.751.0.7511598.
Both ran offscreen with the same bridge, place and ten seconds of fixed simulation
in Run. The full copy's executable code matched the installed Studio byte for byte.
Across the 25 pairings, 139 of 142 stages always matched at all 597 to 601 common
frames, comparing the recorded hashes of 530 bodies and 35 probes. At least one
pair matched all 142. The same three stages varied between repeats of each build
(`hills`, `water`, `far 1000000`). At the five steps with full samples, the largest
position difference was 0.00049 studs, also seen between runs of the full copy.

On 7511605, five complete runs per copy again matched on 139 stages across all
25 pairings and on all 142 in at least one pair. Each recorded the same 417
events by kind and arguments, ignoring order and timing. Across 473 to 601 common
frames, the same three stages varied. Only `water` and `far 1000000` varied
within this set of full Studio runs. The largest
sampled position difference was again 0.00049 studs. An additional headless
run skipped simulation steps after step 48 and was excluded.

On 7511608, three headless runs matched three of 7511605 on every stage but the same three, and
`ControllerManager` in one run whose frames were longer on a busy Mac: it follows the frame. Masses,
centres, inertia and materials were equal.

Studio writes each `save` to a private file first. Until the replacement succeeds, the host
links the finished file into the session's [recovery folder](HEADLESS.md#beside-other-studios-and-when-it-is-killed)
as `Renium.rbxl` or `Renium.rbxlx`. Before replacing the open file the host
checks its device, inode, length and modification time against the last open or save.
If another editor changed it, save to a different path to keep both versions. A writer
that ignores file locks can still race the final check. Explicit `close` discards unsaved edits.
On idle shutdown the listener saves a copy beside `FILE` and records its path in `FILE.recovered`.
Whether the place has unsaved changes comes from Studio's own notices about each change. What
counts is what Save would write: properties, attributes, tags, terrain and objects that come, go
or move, also into or out of a folder with `Archivable` off. A `run` that only reads leaves the
place clean, and so does moving the editor's camera. With a Studio whose code the host doesn't
know, the place always counts as changed. A
callback that moved a folder after Save left the new parent in the recovery copy and
the old parent in the original file.

`capture` reads PNGs from Studio's offscreen Metal viewport or the named `panel`.
A panel needs a unique title for capture. On the matched build a picture waits
for the view to load, [as on Windows](HEADLESS.md#methods). A renderer that has just
started took 1.2 to 1.7 s for its first complete picture of the Baseplate template.
Later ones took about 50 ms. A change of size resizes the
camera and renderer. After the picture the view has the size from `--size` again.
When simulating a device at actual resolution, the camera keeps the device's size,
even for a smaller picture. Studio's lighting needs one row of a Metal texture
for every 32 × 32 tile of the screen, including partial tiles. Up to 16,384 tiles
fit. For example, 5120 × 2880 fits. At 7680 × 4320 scripts can still use the
camera, but to take a picture you must reduce the simulated resolution.
In Solo, `on` picks the player's or the server's camera. The server's view draws on the
player's graphics device, and only while a picture of it needs that.
A picture beside a recording gets the size of the recording. Beside a `draw` it gets its own. A recording takes `frames` and `fps`, and `finish` can end it early.
`sound: true` requests a WAV alongside the frames. It records only Studio's stereo
output. Without a compatible output unit the pictures still arrive and the response
omits `sound`. `draw` runs the viewport for a given duration without producing files.
At 60 `fps` with sound the M1 Pro recorded 59 to 60 PNGs per second, at 1280 × 720 as at 1920 × 1080,
in an empty place and in a game. For that the graphics card copies each frame into ordinary memory (reading
one from its texture took the processor 29 ms at 1920 × 1080) and `png.h` packs it in 10 ms, where ImageIO
took 45. Encoding is limited to two frames at a time.

`look` lists visible controls. Use the same names or coordinates with `input` for keyboard,
text, mouse, wheel, touch and gamepad events. Gamepad input uses a GameController
snapshot in the selected process. It connects at the first event and disconnects on Stop.
Simulated controllers and a headset are those of Studio's own emulator.
The clock of touch gestures stops for a slow frame as `docs/HEADLESS.md` describes. The
plugin tells the library what a frame or wait may count with an `os.date` that no calendar has.
For an open plugin panel, pass its title or ID in `panel`.
`input` with `on` set to `edit` initializes Studio's camera controls on the first
viewport input. That takes one render step. The camera keeps working after Metal
is released. Studio's own Select, Move, Scale, Rotate, Transform and Pivot tools
handle the mouse when a plugin gives it back.
`plugins` lists the plugins, also those from the store, toolbar actions, panels and current menu. Use `press`
with an ID or unambiguous text to trigger an action, toggle a panel or choose a menu item.
Pass `files` to `run`, `input` or `press` to answer a file prompt. Studio sees private
copies for the duration of that request. The host delivers a saved selection to the
first path. An unanswered prompt cancels, and unused file choices expire with a warning.
A plugin that asks for access to files (`PromptAccessFilesAsync`, `PromptAccessDirectoryAsync`) gets
the real ones. The sandbox opens those paths alone, and beside them the `.rbxfs-…` files through
which Studio writes. Studio remembers in the private home what each plugin may use, and a later
session opens the same paths again. What a plugin was allowed in ordinary Studio does not count here.

During preparation, `layout.cpp` compares the arm64 instructions in Studio with `layout.txt`.
That table and all addresses in `view.mm` come from 7511598. Nearby functions and calls in
both directions help identify a function that was compiled anew. A repeated call to the
same target gets only one vote. If two functions compete for the same address, only a
better match can claim it. A virtual method can also be confirmed by its slot.

`layout.py` reads each field, register and method that `view.mm` needs. It can find a call
in a moved block if the same caller makes it exactly once in both builds. Any of three
methods can locate the view's table, whose other methods still have to fit in order.
If a saving depends on something missing or ambiguous, preparation leaves it out with a
notice. Only when the view itself does not fit does Studio keep its normal graphics path.
See [the checks on earlier Studios](updates.md#when-roblox-brings-out-a-new-studio).

To add a saving, put the address into `view.mm`, into the lists of `layout.py` if it changes code, and
run `layout.py --write`. A field of Studio's is `at(place, offset)`, where the instruction at that place
reads the same field of the same class. An instruction that only happens to have the same number is worse
than none: a script thread of 0.750 has its fields elsewhere, and such a place crashed Studio there. What
belongs to the C++ library is `library(offset)`. `--write` refuses any other number.

`ReniumEngine.words` beside the engine lists every instruction the preparation changed: the address as linked (u64) and
Roblox's own word (u32), little-endian. rbx finds Studio's functions by following their calls, and with this list it does
so in Roblox's code. Without it rbx cannot use the engine's own way to save a snapshot or to undo a selection.

Studio copies the player's settings before the Solo startup step that waits for them.
When Roblox asks Studio to retry in five seconds, that wait cannot change the current
player. Solo continues with the copy it already has. Studio still processes the reply
or its fallback for the next test.

Studio opens no place before its own dialog for that, a window nobody sees here, says
that it is on view. The dialog waits for the picture of its spinner first, up to a second.
A label in `RobloxPluginGuiService` therefore counts as loaded.

Old collision shapes are converted ahead as on Windows (see "Meshes that an older Studio
saved" in `HEADLESS.md`), by `convertShapes` in `view.mm`. In a place with 62,000 instances the 449
shapes of 1,476 meshes took Studio 1.6 s, and take 0.12 s here. Every mesh got the same
shape, mass and inertia as from Studio's own conversion.

Studio asks Qt for Builder Sans and Fira Mono at the start, and Qt searches the names of
every font on the Mac for a family it does not have, 0.06 to 0.37 s. `prepare.sh` keeps one
file of each, and `FFlagStudioLoadInBuilderSans` makes Studio load the first.

These changes together, in turns with the kit before on the M1 Pro, middle of the openings:
a place with 62,000 instances 5.0 to 3.1 s and a small game 2.5 s both times (five each), and while Roblox refused
the settings the same place 7.8 to 4.0 s, the small game 7.8 to 2.1 s and a second big one 6.4 to 3.3 s (three
or four each). The footprint stayed the same.

A script that reads an object becomes Studio's current script until its run ends. Luau already
looks up a path such as `WHEEL.Position` while it loads a command, if an earlier command has
left an object as `WHEEL`, and a command that only loads has no run to end. After Stop that
command is gone, and the next change that Studio drew in Edit still asked it for its script.
In Game B that ended Studio within 5 to 20 tests. `loadBytecode` in `view.mm` puts the
script before it back after each load.

`prepare.sh` reads the built-in plugins' setting declarations from the local
Studio package. The adapter registers defaults and versions for each model
without loading the omitted panels. Run and Solo get a smaller set than Edit.
Studio supplies the values returned by `GetFastFlag`, `GetFastInt` and
`GetFastString`. Prepare a new kit to pick up these declarations.

Studio runs its normal render steps and updates the camera and GUI without drawing.
The first `capture`, `draw`, game screenshot, check of a pending image's `IsLoaded`
or queued texture starts the renderer. When no frame is due, ContentProvider
fetches the detached images that Studio's CoreScripts preload at Solo startup.
It can also handle a game's `PreloadAsync` on the client for hidden or detached
image labels, bare asset IDs, thumbnails and local PNG files. Studio checks the
download status and the Mac reads image headers from the same buffer. Visible
labels, plugins, servers and requests with fetch status listeners keep the
texture queue. A visible label can read `IsLoaded` in its completion callback.
Studio releases it ten seconds after capture or drawing ends.
Counters that a script holds from `Stats.FrameRateManager` then keep their last number.
Set `--linger SECONDS` or pass `linger` with a request to change that delay.
Game screenshots, preloads and pending images keep it active for five seconds. Overlapping
requests keep it active until the last timer expires. Returning to Edit caps the
remaining delay at ten seconds, and a test with several players releases the
editor's renderer at its start. Images that a stopped test was still loading
go on loading in Edit. Active recordings still finish.
Sign-in and unmatched Studio builds keep the original graphics path. Prepare a
new copy to change versions.

The launcher sets mimalloc to return unused pages promptly. On the matched builds,
Studio reads its script bundle when Play needs it. It runs its own checks immediately,
as it normally does once the start page is ready. The copy also uses the Windows
settings for replication cleanup and pooled control blocks.

The Mac keeps Studio's default HTTP connection cache. In 12 paired Solo starts
on an M1 Pro with 0.751.0.7511605, switching from eight to the default
cut the median wait for the first server reply from 3,940 to 194 ms. Five
waits hit the five-second deadline with eight connections and none with the
default. Median footprint just after Stop rose from 216 to 217 MiB.

For file transfers the Mac uses Studio's own HTTP/2 fallback from the start,
as on Windows and Linux. In a test copy of 0.751.0.7511605 with an empty
asset cache, the test stopped delivering replies on one HTTP/3 connection
after 95 packets. Studio started no other web request for 60.0 seconds.
A place with 62,000 instances opened in 64.7 seconds, compared with 3.7 on a healthy
connection. With `DFIntHttp3ConnectionRaceLostLimit` set to zero, Studio
made no HTTP/3 attempt and opened the place in 4.1 seconds under the same
test. Solo and the first client picture succeeded in all three runs.

## Checking the physical footprint

On macOS, `private_mb` and `peak_private_mb` come from the process's physical
footprint. With the original allocator and `MIMALLOC_PAGE_COMMIT_ON_DEMAND=1`,
Studio could write to previously released pages while macOS still counted
them as reusable and excluded them from the footprint. The launcher now
commits pages on reuse.

Run `bash mac/tests/footprint.sh PREPARED_FOLDER` to check the copy's allocator
and launcher settings without starting Studio. It writes 21 MiB in 12 KiB blocks,
releases them, then does it again. On the M1 Pro with builds 7511598 and 7511605,
the second pass added only 512 KiB to the reported footprint with the old
setting. With eager commits it added 21,856 KiB and returned to the starting
footprint after release.

On 7511605 with the `1f0d37d8b` adapter, 54 alternating Run and Solo tests
checked physics, the player and the return to Edit. This adapter predates
the change to load editor fonts. With eager commits, five seconds after Stop,
`private_mb` was 513 MiB at test 6 and 572 MiB at test 54. Peak footprint was
983 MiB. At the two stops, zero OS pages in the inspected medium allocations
were marked reusable, down from 4,302 and 4,789. Those counts include space
between live blocks, so they cannot correct older readings retroactively.

## Smaller allocator pages

On Macs with 16 KiB pages, `pages.py` finds the allocator routines by their
instructions and both heap templates by their contents. It gives the bridge
the addresses of the allocator's mapping and decommit calls. When everything
matches, preparation links the copied engine to its own `librenium-mi.dylib`. The crash handler
keeps Roblox's original signed library. A small allocation page keeps its
64 KiB address range but puts its slots and metadata in the first 16 KiB.
One surviving object then keeps just one OS page occupied. The allocator
commits each range as it needs it, including on reuse. The second pass above
added 21,888 KiB on both builds. Unmatched copies keep eager commits.

On the same 7511605 test with commits on reuse, the 64 KiB control used
471 MiB after test 6 and 536 MiB after test 54. The 16 KiB version used 424
and 466 MiB respectively. Peak footprint fell from 947 to 920 MiB. At test
54, pages for blocks up to 1 KiB held about 105 MiB of live blocks in both
runs. Free space on those dirty pages fell from 92 to 45 MiB.

Before the decommit change below, resident memory (`working_set_mb`) could
grow with the smaller pages. At test 54 it was 1,174 MiB in the control
and 1,791 MiB with the change. In regions tagged 100 and 240, macOS marked
465 and 1,152 MiB reusable respectively.
No live small or medium ranges sampled at either stop were marked reusable.

In a second comparison on `d7c98b545`, the engine and control each passed 24
alternating tests. From test 6 to 24 the unused space on dirty pages for blocks
up to 1 KiB grew from 64.8 to 97.3 MiB with eager commits, and from 30.9 to
44.1 MiB with smaller pages. Both held about 106 MiB of live blocks at test 24.
The engine used 72.8 and 71.1 CPU seconds respectively.

## Returning unused memory to macOS

On a matched allocator, the bridge replaces the backing of
whole pages when mimalloc decommits them. The addresses stay reserved and
macOS supplies zeroed pages on demand. Only the allocator's decommit call
uses this path. Partly occupied pages stay with the allocator.

On 7511605, a successful `MADV_FREE_REUSABLE` sometimes left released pages
dirty or compressed. In one run, 835 MiB of those pages had no allocator
owner after 24 alternating Run and Solo tests. The engine held 1,398 MiB
five seconds after Stop. With fresh backing it held 534 MiB, with about
241 MiB of live allocations in both runs. Savings varied. An earlier run
already reached 534 MiB without this change.

On the M1 Pro with the new bridge, 120 alternating tests took 450 seconds
including the five-second pauses after every sixth Stop. Footprint was
467 MiB at test 6, 522 at 24 and 581 at 120, peaking at 1,417 MiB. The
process ended the series with 758 MiB resident. Replacing the backing
increases the number of VM regions. Memory comparisons should include both
allocator tags (100 and 240), since new backing uses tag 240.

`mac/tests/footprint.sh` now loads the prepared bridge for matched builds
and checks that the 21 MiB batch leaves resident memory after collection.
It also checks that the first and last blocks have separate backing. A single
live slice could keep an entire arena's unmapped pages in RAM even after they
disappeared from both RSS and the physical footprint. The bridge now splits
new private arenas into 64 KiB slices before the allocator touches them.

On 7511605, 30 seconds after six Solo tests in a second big game, the editor's footprint
was almost unchanged at 529 versus 528 MiB. Closing the editor freed 1,677 MiB
of system memory before the split and 749 MiB after it. These are changes in
internal, wired and compressor memory combined. Other processes' footprints
fell by 23 MiB in both runs. Neither run wrote to swap. Earlier process
figures alone can understate the cost of keeping an editor open.

When the allocator returned several slices at once, the bridge used to give them
one VM object again. It now preserves the 64 KiB boundaries on reuse too. The
test checks both allocation passes. In a separate pair of the same six Solo tests,
closing the editor freed 763 MiB before this change and 562 MiB after it. Other
processes fell by 21 MiB in both runs. The editor reported 527 MiB in both.
Each run took 97 seconds and used about 62 CPU seconds in Studio. The number of
VM regions at rest rose from about 68,000 to 80,000. In an isolated loop that
allocated, filled and released 2,064 MiB in 24 MiB batches, the split cost an
extra 34, 77 and 52 ms of CPU time for blocks of 12, 64 and 1,024 KiB respectively.

For blocks of 8 to 64 KiB the allocator reserves eight 64 KiB slices together.
We first limited the slots to 184 KiB so a few surviving blocks kept less
of that range resident. After 24 alternating tests, unused slots on
dirty pages in that size range under tag 240 took 22 MiB, down from 50 MiB.
An isolated loop allocating 2 GiB in those sizes averaged 0.33 CPU seconds,
up from 0.26 over four runs each. In Studio, footprint after Stop fell from
467 to 458 MiB at test 6 and from 581 to 572 MiB at test 120. Both runs
grew by 114 MiB. Peak footprint fell from 1,417 to 1,407 MiB.

## Sizes of blocks during Play

Studio asks for the same few sizes many thousand times, and the allocator rounded
them up by a tenth on average: 464 bytes to 512, 648 to 768 and 2,900 to 3,072.
`pages.py` moves ten of its limits to what Studio asks for, 208 bytes for records
of the undo history, 464 and 656 for parts and their places and 960 to 3,472 for the
interface. A size just above a limit that moved down, or up to one that moved up, can
cost a little more than before.

Moving the limits of 448 and 640 to 464 and 656 came first. On 7511605, eight
seconds into Play, mean footprint in Solo fell from 981 to 956 MiB with that.
The editor, local server and two players together went from 2,116 to 2,082 MiB. We ran each build twice, reversing the order, with the same
driver and place. Mean time to start was 2.72 and 2.75 seconds in Solo,
7.03 and 7.15 with two players. The saving depends on the mix of objects.

The allocator needs 192 bytes for its header, up to 16 for rounding and
four bits per slot. Allowing for that in place of a fixed 512 bytes plus
the bitmap lets nine 1,792-byte objects fit in one 16 KiB page. Eight fit
before. Game A had over 40,000 of these objects in Solo.

Larger blocks can leave much of 16 KiB empty: five of 2,816 bytes fit, and six almost.
A slice of the allocator's now takes the fewest of its four such pages that leave at
most 1/32 of them unused, or else 1/16 and so on.

The server used to reserve two buffers for each object it might send to
players, even objects outside streaming range. Both readers already know
how to make a buffer on demand. As on Windows, headless uses that path and
skips the reservation only when it can change both readers. The network
also asks for 16 KiB aligned to 16 KiB. Starting the blocks one slot into
the range gives that alignment without taking a 32 KiB block.

On the M1 Pro with 7511605, these changes together took Game A from
650 to 640 MiB at rest. Eight seconds into Solo it went from 1,841 to
1,740 MiB. The editor, server and two players together went from 3,216
to 3,101 MiB, of which the server accounted for 949 and 865 MiB.

## Luau pages during Play

Luau asked for 129 MiB of pages for small objects in a single player in an
empty place. It divides each page into blocks of one size. Rodium now gives
it 14 KiB pages in place of 16 and 32 KiB, with the same 24 bytes reserved.
Nine fit in 128 KiB with room for the allocator's header. Large objects keep
their own allocations. This takes no extra garbage collections.

On 7511605, eight seconds into Play, Solo used 465 and 469 MiB instead of
475 and 476. In a separate server test the player used 373 and 374 MiB
instead of 381 twice. The editor, server and player together used 791 MiB
both times instead of 802 and 804. With two players, the four processes
used 1,148 and 1,143 MiB instead of 1,168 and 1,170. Both builds ran in
both orders with a floor and a falling ball. No pages went to swap.

The smaller ranges cost CPU time in a loop that allocated 2 GiB in blocks
of 8 to 64 KiB on two threads, 0.54 seconds instead of 0.42. In Studio,
two runs of 24 alternating tests used 99.7 CPU seconds in all, against
99.8 before. Median Solo starts took 1.30 and 1.33 seconds, previously
1.34 and 1.29. Run took 0.39 seconds on both builds.

Workers now share two heaps for medium blocks. If one is busy, the allocator
can try the other before falling back to a worker's own heap. With 128 KiB
ranges, median CPU time for the 2 GiB loop fell from 560 to 475 ms on two
workers and from 1,275 to 1,165 ms on four, over four runs per setting.

## Statistics and incoming packets

As on Windows, Studio reserves twice the size of its statistics digest instead of
five times, so it can merge samples more often. The server takes up to 4,096 packets
per read instead of 100,000. The rest wait for the next read.

On 7511605, eight seconds into Solo in a small place, footprint went from 473 to
470 MiB. In a separate test with one client, the editor, server and client together
went from 792 to 784 MiB. The server alone went from 238 to 232 MiB.

## Profiler buffers

Studio's profiler maps an 8 MiB event buffer for each thread it records and 16 MiB
for its labels, and more for every snapshot, then writes zeros over all of it. macOS
already supplies zeroed pages for such a mapping. Rodium leaves those pages alone, as
"Large blocks that Studio clears" describes, so a page takes memory once the profiler
uses it. The buffers keep their size and the profiler works as before.

The idle view ends each MicroProfiler frame where Studio's renderer would.
In Solo the two views share one frame, so only the main view ends it.
Without that call a two-second recording on a separate server or client
contained just a 696-byte header even with the simulation running at 60 Hz.

On 7511605, nine event buffers and the labels took 88 MiB after 18 alternating
Run and Solo tests, and under 0.2 MiB with the change. Five seconds after Stop,
footprint was 341 MiB at test 6 and 357 MiB at test 24. An earlier build had 458
and 509 MiB. That build also still started Metal in Solo.

After an in-process recording, the MicroProfiler can keep its temporary
buffers because there is no client to disconnect. On return to Edit, headless
now asks for the same cleanup Studio requests on disconnect. The profiler
waits for writers at a frame boundary. It keeps manual sizes, active groups,
recordings, connected clients and pending resizes undisturbed.

On 7511605 we ran four Solo tests in each editor, recording three seconds
five times with `rbx perf`. Fourteen seconds after the last Stop, footprint
fell from 236.1 to 227.1 MiB. The temporary buffers held 8.2 MiB of dirty
pages before the change and none after each Stop with it. All ten saved
captures decoded after the editors exited, with 173 frames each.

Studio keeps a fixed GPU event ring through that cleanup. Once Studio
pauses writers and resets its frame markers, headless returns whole pages
behind the reader. It leaves unread events and both cursors intact.
On 7511605, two Solo tests with `rbx perf --seconds 3` and `rbx perf scene`
left 5 then 9 dirty 16 KiB pages in that ring after Stop. With the change
it kept one page each time. Both recordings decoded after exit, with 172
and 173 frames.

## Stacks of finished tasks

Studio runs its tasks on stacks of 256 KiB and keeps about 590 of them for the next
tasks. A stack kept every page that any task had ever reached. On the matched builds
a finished task's stack gets fresh, demand-zero pages just before Studio puts it back.
Only its top page stays, which holds Studio's own header. A stack that is still in use
is left alone.

On 7511605, these stacks took 11.5 MiB five seconds after Stop at test 6 of 24
alternating Run and Solo tests and 14.3 MiB at test 24. With the change they took
9.2 MiB, one page each, at all four samples and at all 20 samples of a run of 120
tests. Tests that take pictures reach deeper. In an earlier build the stacks held
50 MiB after 18 tests.

One second after the host reports rest in Edit, headless takes the free stacks of every
size out of Studio's lists, as a new task would, and gives back all their pages. It keeps
the addresses, and when Studio asks macOS for a stack of that size, it gets one of these.

With the profiler buffers and the stacks, footprint after Stop was 334 MiB at test 6
and 391 MiB at test 120, of which about 12 MiB is the recorder that took the samples.
The build before the profiler change had 458 and 572 MiB in the same series, and still
started Metal in Solo. What still grew was the allocator's pages, from 285 to 333 MiB.

## Free blocks between those in use

What outlives a test lies scattered in the 512 KiB ranges for blocks of 8 to 64 KiB.
macOS keeps every page of such a range in memory, also those of the free blocks. One
second after the host reports rest in Edit, headless takes these free blocks from the
allocator and gives their whole pages back. It holds the blocks until the next request,
so nothing can use them meanwhile, and then returns them. A page comes back zeroed when
the allocator hands out its block again.

On 7511605, with 24 alternating Run and Solo tests, footprint five seconds after Stop was
290, 295, 301 and 305 MiB at tests 6, 12, 18 and 24, and 299, 305, 310 and 313 MiB without
this. `mac/tests/footprint.sh` fills such ranges, frees most of their blocks and checks
that footprint falls at rest and that the blocks in use keep their contents.

## What every test left for good

A block that stays after a test keeps its page of 16 KiB, however small it is. A recorder
that kept the call path of every live block found 2,121 blocks (446 KB) that tests 7 to 12
of a run on 7511605 left behind. Three changes lowered that to 1,154 blocks (261 KB).

- The host wraps every request in a command of 1.6 KB. Studio's log and the undo list of
  the command bar each kept a copy. Now Studio no longer prints these commands, and the
  bar's undo list is emptied before each one.
- Studio's workers have no autorelease pool. In every test they ask macOS for the cameras
  and for other running copies of Studio, which left 12 and 4 blocks per call. A pool now
  surrounds each of these three calls, and the thread keeps its latest answer.
- Studio counts every flag that a test asks for. The first tests added about 13,000 names
  of 32 to 80 bytes, which alone kept 307 pages (4.8 MiB) after 18 tests. As on Windows,
  each thread now takes them from a heap of its own, and they keep 92 pages.

A later recording of 60 tests found no growth in what is in use: 130 MiB after 6 tests and
after 60. But about 90 small blocks (14 KB) of each test stayed, spread over 12 pages that
could then never be given back. Three changes remove some of them:

- More calls to macOS on Studio's workers have a pool: the version of macOS for the
  telemetry, the cookies that Studio searches for local secrets, and its message bus.
  A task of Studio's that waits for a lock can go on in another thread, so a pool
  surrounds only what never waits for one.
- Qt's offscreen screen lists each window that was drawn, also those of finished tests,
  until the picture of the main window gets a size. At rest headless sets the size it has.
- The command bar evaluates through the debugger's server, which keeps what each command
  returned until the place closes, so that a person can open it. For the host's own
  commands headless gives Studio a list that ends with the command.

In a recording of 36 tests, what tests 7 to 30 left kept 280 pages with hardly anything
else in them, 434 before. The rest are mostly things that Studio itself never lets go of,
a few blocks at a time: Output's lines, messages that wait for macOS's main queue, the
object for each game and an input object of each Solo test.

The total doesn't show the difference: it was 235 and 237 MiB after 24 tests with and
without these changes, side by side, and 257 and 256 after 120. From test 80 on it
hardly rose in either.

On 7511605, each Solo test left six headings from the Properties panel in Qt's list
of rows that span both columns. Their index records shared about 2 MiB of pages
after 96 tests. Rodium keeps the rows and values and skips this formatting in the
hidden panel. A recording of 24 tests then found no new records from those headings.

Two calls that build URLs for Studio's local settings now have autorelease pools of
their own. Each call finishes on the same worker, while the whole read can resume
on another. After 36 Solo tests on 7511605, pages at most a fifth full held 97
string buffers from these calls. They were the only occupants of 55 pages. The
same recording after the change found none of those.

Studio also writes each of these URLs to its log. The worker has no pool, so the text
made for the log stayed until exit, two blocks for each Solo test. In a recording of 96
tests, those from 66 of them were the only occupants of 14 pages. There are only a few
such URLs, so headless keeps each one and its text and hands it out again. In a small
program, 1,000 reads left 1,002 blocks before the change and 2 after.

Rodium reads the sign-in file before Studio looks for cookies. It gave the found cookies
back in a way that kept them until exit on a thread without a pool. Studio now takes them
over. In the same program, each look with four matching cookies left 14.7 blocks before
and about 2 after. Those stay even with a pool around the whole look, so they are macOS's.

Studio can keep the first input object of each Solo test and its control
block for dozens of tests before releasing a batch. On Qt's main thread
these pairs now share pages with the session history. Telemetry counters
and their names share pages with the fields Studio sends with them.
In separate allocation traces after 24 Solo tests, the same 25 input
pairs occupied 50 different 16 KiB pages before the change and two after.

In two runs of the same small place on 7511605, six seconds after tests
6 and 96, footprint went from 187.6 to 197.9 MiB before these changes and
from 188.3 to 197.4 MiB after. The last reading after another 14 seconds
was 198.2 and 197.7 MiB respectively.

Network buffers that survive Stop can keep pages full of holes. Two calls in
Studio's network library now allocate on the same per-thread heap as other
long-lived data. Studio still decides when to release each buffer.

On 7511605, 20 seconds after 96 Solo tests in a small place, footprint went
from 207.7 to 200.4 MiB. In a separate comparison of 36 tests per build on a
shared Mac, median CPU time per test was 3.37 and 3.33 seconds. Median Solo
startup took 1.87 and 1.91 seconds respectively.

We also replayed 795 `rbx` commands on 7511605, including nine rounds of
editing, Solo and two-player tests, captures and profiling. With both the
network and profiler changes, the editor grew from 231.6 MiB after round
one to 242.9 MiB after round nine. Before the changes it grew from 244.1
to 271.5 MiB. We measured footprint after eight seconds of rest in the
first round and fourteen in the last. Of the 11.4 MiB still gained,
10.8 MiB was in allocator pages.

A recording of five such rounds showed what each of them left. Studio keeps the names of
plugin actions by the ID of each test's place, and they took 25 new pages a round. Counters
of its performance control took 20. Studio now erases those counters itself, with a setting
it already has. The names share pages with other long-lived data. A new test's actions
take over the rows of a game that has closed, with their flags reset.

The heaps for such data lost pages too. `mi_heap_new` makes heaps that put a full page in
a list of its own and leave it there when other threads free its blocks. After the five
rounds 349 pages with room stood in that list, 117 of them less than an eighth full. The heaps
now have tags of their own and come from `mi_heap_new_ex`. They give a full page away, and any
thread that needs a page of the same kind takes it once it has room. In a small program with
Studio's allocator, the 600 blocks left by 40 rounds lay on 128 pages instead of 600.

Studio at rest once hung with such tags. In mimalloc 3.1.6 a thread that looks for a page and
finds one of another tag gives it back. If the last block on it has just been freed, the thread
frees the page and waits for a mark that it took away itself. `pages.py` has the tag compared
before the page is taken. Eight threads that swap blocks of four tags hang within 0.3 s in
Studio's library, and went through 152 million swaps in 30 s in the copy. With any other
allocator the heaps stay without tags.

## What tests of finished games left

A `SurfaceGui` holds the part it is shown on, and a `UIDragDetector` what
it is dragged in and, once used, itself. In ordinary Studio such a part stays for good if the
game takes it out of the world without `Destroy`, or never puts it there: about 240 KB with every test of
one finished game. When the last copy of the place is gone and the engine rests, headless parts those
that nobody else holds or can reach. It does the same on Windows and Linux.

A recorder that kept the maker of every block showed what else tests of that second game
left on the Mac. Of the 120 pages (1.9 MiB) that each test took for good, 80 were for these parts.
The others were single blocks of some 120 makers. Those that held the most leave
nothing any more or lie together: Studio's latest session changes, FreeType's memory, the
texts of `NSURLComponents`, which app is in front, AppKit's event observers, the version
of macOS in telemetry, and the `EngineContext` of each game.

On 7511605, three local tests with two players left all 12 cancelled process
watchers and all three server tasks in Edit. The launcher now releases each
watcher after cancellation and the task once it has the process ID. A termination
handler lets Foundation finish without waiting for the launcher's worker to run
an event loop. The worker also drains a pool after looking up Studio's path.
In five more tests, all 20 watchers and five tasks were freed after Stop.

The small game loads its pictures through the renderer, so every test starts Metal. Right after such a
test Studio holds 250 to 700 MiB, until the renderer goes five seconds later. Each one also left
0.55 MiB for good, on 35 pages, from about 15 makers:

- Cocoa's event loop empties an autorelease pool on every turn. Offscreen Qt's loop has none, so
  what Metal creates on the main thread stayed, such as 130 texture descriptions a test. Each
  event has a pool of its own now.
- Qt keeps icons at every size it has drawn, up to 10 MB. At rest headless asks Qt to
  clear the images and drop their invalid keys. In a separate small place on 7511605,
  after 24 Solo tests the cache held one image and one key, down from one image and 163 keys.
- LogService's latest 512 messages lay as scattered as its web requests.

What Studio keeps of the last test alone, 7.5 MiB until the next one, lay on 20 MiB of pages
that held nothing else:

- LogService's latest 512 web requests. Each is a table of a dozen blocks, 0.5 MiB in all,
  and they were spread over 7 MiB of pages. The names in the web cache and the telemetry
  that waits to be sent were as scattered. All of these have pages of their own now. Telemetry
  has a heap apart from the others: it goes all at once and left holes between them.
- Up to 100 unused objects of each of ten classes, such as `Decal` or `TextLabel`, which
  Studio hands out again. When it runs out of memory, it empties these stores with a
  function of its own. Rodium calls that function at rest.

The place with 62,000 instances went on growing after that, by about 0.6 MiB a test. A recorder that also kept
what the blocks held showed why:

- The game asks what its passes cost. If a test ended before the answer was there, Studio's
  task waited for it until exit, about once in four tests, with its stack and all it held. At
  rest, headless ends a wait for an answer that only waiting tasks still have. The task goes
  on with neither a value nor an error, as when Studio stops one itself. Up to twelve tasks
  can wait for one answer: Game B asks for 78 products and passes, and all 78 tasks
  stayed when Solo stopped too early for it.
- Studio's threads have no autorelease pool. The names of the cameras, which every test lists,
  stayed in them. The list has a pool of its own now.
- libdispatch keeps up to 1,024 used blocks of 64 bytes for each thread. A few came with every
  message Studio sends itself and every question whether the camera may be used, and each held
  a page. These, the web addresses of Studio's look for local secrets, and what describes a
  property that an `InstanceProxy` has used lie on pages of their own now.
- Studio collects what scripts no longer use in small steps, and only once enough of it has
  gathered. Until then each test left what Edit's plugins had connected to, on about 15
  pages. At rest, Studio's own job for this now collects all of it once, with Studio's own
  function. It takes 4 to 21 ms for the 16 MB that Edit's scripts hold in this game.

Footprint at rest in MiB, each game in a session of its own. These measurements predate
the removal of the standard undo history and used a temporary file for sounds.

| Game | | opened | 1 test | 5 tests | 10 tests | 20 tests | 30 tests | 50 tests |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| The second game | before | 575 | 612 | 636 | 647 | 662 | | |
| | now | 493 | 517 | 531 | 539 | 544 | 548 | |
| 62,000 instances | before | 434 | 472 | 488 | 492 | | | |
| | now | 374 | 404 | 415 | 413 | 420 | 422 | 427 |
| The small game | before | 170 | 207 | 226 | 233 | 245 | | |
| | now | 171 | 198 | 214 | 220 | 225 | 222 | |

What still comes with each test is what Studio keeps a limited number of, such as its latest
1,000 session changes, and telemetry until it is sent. The first tests also leave pages that
are less than an eighth full, about one for each thread and size of block: 377 once the place
with 62,000 instances is open, 1,223 after 5 tests and 1,360 after 20.

## What a finished game holds once it is open

Roblox makes every part before it reads what is set in it. So each part first gets a body
of 760 bytes for the physics, which goes when the part turns out to be anchored. The
bodies lay between the parts and left a hole beside each: 60 MiB in a game with 60,000
anchored parts. They come from a heap of their own now, whose pages go with them.

Footprint at rest, six seconds after the last request, in MiB, side by side and before the
changes under "What tests of finished games left":

| Game | | opened | 1 test | 5 tests | 10 tests |
| --- | --- | --- | --- | --- | --- |
| The second game | before | 654 | 690 | 712 | 732 |
| | now | 575 | 611 | 632 | 648 |
| 62,000 instances | before | 488 | 525 | 544 | 548 |
| | now | 434 | 472 | 488 | 492 |

"Now" also has a change by which Studio itself, not a connection for each object, tells
headless that something was edited. The small game has few parts and didn't change.

`wait` keeps headless awake on purpose, so memory that is read right after a `wait` is
about 25 MiB higher in these games. To see it at rest, wait outside headless.

Headless Edit opens the place without taking a snapshot for Undo. Plugins can still
cancel an active recording. See [the headless protocol](HEADLESS.md) for recording
events, temporary history and the time of the last edit.

The Mac uses Studio's own switch to keep a single list of unique IDs, as Windows and
Linux do. Opening a place with duplicate IDs still fails. IDs survive saving and copying.

Studio could end when Undo brought back a union, in ordinary Studio too: it asked an
object that was not in the place yet for its part of the physics. It now goes without.

Studio decodes most sounds when it opens a place, 36 MiB in the place with 62,000 instances and
44 in the second game. Rodium keeps the decoded samples in memory in Edit
and in every test. Earlier builds wrote large buffers to a temporary file.
The footprints above were measured with that file.

When a local server starts, Edit offers it a read-only snapshot of whole pages
in the live samples of 64 KiB or more. The server passes it on to its players.
Each process still decodes its own sounds. Before playback, it compares every
byte of a candidate and asks macOS to share equal pages. A write, for instance
at a loop point, gives the mixer a private page. After ten seconds each process
drops its lookup table and the unused pages. If the Mac cannot pass the memory
to a child, Studio uses that child's own buffers throughout.

On the M1 Pro with 7511605 and the place with 62,000 instances, after dropping the table, the
server shared 2,163 of these 16 KiB pages. Each of two players shared 2,249
and had five private pages. Together that avoided 104 MiB of duplicate samples.
In two tests the players set different loop regions on the same sound, played
independently, changed the regions 70 times each and paused and resumed.

In a Solo test the player decodes the same sounds again beside Edit's, in one process.
It now looks for each in Edit's in the same way, 27 MiB in Game A.

Edit keeps the texts of scripts, the data of meshes for the physics and the points of their
hulls in blocks of 1 MiB that it can pass on, as in the Windows and Linux build. A server
reads the texts and the data again from the place, a player gets the data from the server,
and both work out the hulls themselves. They then look for the same bytes among Edit's,
compare all of them and use Edit's instead of their own. In Game A these are 34, 13 and
20 MiB. Edit gives back the pages of a block that nothing is on any more. A server or
player looks until nothing more was found for five seconds. What it compares counts as its
own memory only until then.

Across the editor, server and four players, mean footprint eight seconds
into play fell from 3,004 to 2,828 MiB in two starts per build. Ten seconds
after Stop the editor was within 1 MiB of the build without sharing.
Measure once the lookup table expires. macOS can charge the temporary view
to a player even when it shares every page. In a synthetic test, all 2,192
pages in the view and the child's buffer matched the parent's VM objects
and offsets.

Studio streams long sounds from a file each, 110 MB in the second game, and writes them again for the
server and for the client of every test, though Edit's files hold the same. Rodium gives
the file that is there a second name instead. Three tests in it wrote 798 MB to the
disk before, opening the place included, and 181 now. As many sounds were loaded in both.
The place with 62,000 instances has only three such sounds, so nothing changed there.

The local server and players run in separate processes. They can look up
the name of each long sound in the private session folder's extended
attributes. This keeps no sound alive. Each process checks the bytes before
it reuses a file. If the lookup fails or the bytes differ, Studio writes
the sound as usual.

On 7511605, we ran the second game twice on each build, reversing the order.
Eight seconds into a two-player test, the four processes together had written
472 MiB on average before the change and 217 MiB after, including opening
the place. Their mean footprints were both 2,059 MiB. Loaded sound
counts and total durations matched in Edit, on the server and on each player.
In an isolated test, reusing 220 MiB of sounds took an extra 52 ms of CPU
time to check the files, averaged over two runs of each build.

Tasks that wait for the web end some seconds after a test. What they left stayed until the
next rest, so headless cleans up twice more while Studio rests: 8 seconds after the first
time, and another minute later.

In Game B on 7511605, stopped as soon as Solo was ready, 149 of Studio's tasks were
there after opening and 153 after 16 Solos. While the shared answers above kept theirs, it
was 146 and 470. Footprint at rest after 0, 1, 4 and 16 Solos was 376, 405, 417 and 421 MiB,
and 415 after another minute and one more rest. A small recorder was loaded for the count.

Studio makes the texture packs of `SurfaceAppearance`s with requests, tasks and timers of their
place. When a test ended first, some of these never ran, and Studio kept the whole place for the
packs that were missing. In Game A this was about one Solo in twelve, and each left between 2 MiB
and 1.3 GiB. The same clean-up now drops the packs of a place that nothing else uses any more.
An upload remembers which test made it and takes a reference to the place only when the reply
arrives, if the test is still open. While other work still holds the place and Edit is idle,
Studio checks again once a second.
A small place with 100 MB on `game`, stopped three times while 80 of them loaded, went from 142 to
456 MiB before and to 153 MiB now. Game A has 609 MiB after opening, 684 to 690 after 3 to 18
Solos with a picture after each, and 677 after another minute and one more rest.

A mixed session in a small place, with edits, Solo, tests with two players, pictures and saves, took
203, 201, 201 and 204 MiB at rest after 4, 8, 12 and 16 rounds, 1,277 commands in all.

## What sleeping threads keep

When one thread frees a block that another allocated, only the other thread can reuse it
or release its page. It also keeps its last empty page for each size. Studio has about 45
threads on the Mac, and most sleep once the last test has ended.

One second after the host reports rest in Edit, headless now wakes every thread that
sleeps in Studio's condition variable. The thread collects and sleeps on. The wait
compares a value that each notification changes first, so a notification in between ends
the second wait at once, and a wait with a time limit still ends on time. Threads can share
the address they sleep on, so each one waits a second time only once per collection. The
main thread collects before its next pause. The free blocks above are given back after that.

A page on which something stays is another matter. Only the thread it belongs to could fill
the room beside that, and a sleeping one doesn't. So each thread now gives up all its pages
when it collects, those of the heaps for lasting data included. Whichever thread needs a page
of that size and kind next takes one of these before it starts a new one.
`mac/tests/footprint.sh` checks that new blocks of 64 sizes come to lie on the pages of eight
sleeping threads.

On 7511605, with 24 alternating Run and Solo tests, 86,000 freed blocks waited for their
thread at test 24, and pages without a block in use took 7.9 MiB. With the change it was
6,600 blocks and 0.9 MiB. Footprint five seconds after Stop was 284, 287, 296 and 298 MiB
at tests 6, 12, 18 and 24, and 286, 291, 300 and 303 MiB without it. Before the changes
from "Free blocks between those in use" on, it was 299, 305, 310 and 313 MiB. About 12 MiB
in all of these is the recorder. `mac/tests/footprint.sh` checks the collection with eight
sleeping threads.

With all of these changes, footprint after Stop in a series of 120 alternating tests was
286 MiB at test 6, 299 at 24, 311 at 60 and 322 at 120, with the same recorder. Before
"Free blocks between those in use" it was 334, 352, 374 and 391 MiB. An rbx session of
87 commands ended at 392 MiB after 66 idle seconds, before at 473.

## Tables at startup

Studio's task scheduler links about 65,000 free slots in two tables. Before workers
start, headless checks each group of the 7.7 MiB table against its initial contents.
In an untouched group it leaves one slot per list and returns whole pages to macOS.
If Studio exhausts all 16 lists of a size, it gets the remaining slots of that size
on demand, each at its original address. Studio handles all returns and reuse.
Groups with any change and the separate 1 MiB table stay as they are.

Earlier builds wrote both tables to a temporary file in every process. On 7511605
with a small place, removing those writes cut startup writes from 13.0 to 4.3 MiB.
Eight seconds into Solo, mean footprint rose from 463 to 465 MiB. With an editor,
server and two clients, writes fell from 53.3 to 18.5 MiB in total and footprint
rose from 1,171 to 1,177 MiB (two runs each, reversing the order).

Studio's program lists its pointers in the old form, for which macOS fills in all of
them before the program starts. `fixups.py` writes the same list in the chained form of
newer programs when the copy is prepared, also for Studio's Qt libraries. From macOS 13
on the pointers are then filled in page by page as they are read, and 8.4 MiB of
constant data stay clean. After loading, all 1.23 million pointers of the program and
its libraries lead to the same places in both forms. If a table can't be rewritten,
Studio keeps what it had.

The original comparison on 7511605 included the temporary file. A process had 3.9 MiB
instead of 22.7 when its own code began. Without a recorder, footprint was 227 MiB
after opening and 261, 269, 270 and 277 MiB after 6, 12, 18 and 24 tests. Before,
it was 243, 282, 285, 286 and 292 MiB.

## What Studio keeps for its interface

Several tables that Studio fills in every process, the editor, the server and each client,
only serve windows that nobody sees here:

- Two tables with the English texts of its interface, 14.7 MiB. `texts.py` writes the same
  texts to `Resources/studio-text.pack` when the copy is prepared, sorted by key, and all
  processes map that file and search it. With another language Studio still reads its own
  table for that language. On 7511605 all 27,506 keys gave the text that Studio's tables give.
- The descriptions of all classes, 9 MiB, and the texts of the API docs in them, from a file of
  7 MB that a job read at every start. Studio now reads both when something asks for them,
  with the same functions, in the language that it asked for at the start. Studio's hidden
  Insert Object menu, Insert Service dialog and Properties panel did ask, and stay empty as in
  the Windows and Linux build. In a session of 98 commands, with its tests, nothing else did.
  Read late, all 19,900 descriptions are the same as after Studio's own start.
- 17,700 settings that Roblox sends for its other programs, 4 MiB. As in the Windows and
  Linux build, headless keeps the hash of the name and shares equal values, 0.4 MiB, until
  something looks for the name. Studio then has the same for each of them as without this.
- The icons of plugins' toolbar buttons at the size of the plugin's file, up to 1 MiB each.
  They are kept at 64 pixels.
- The pictures of hidden windows, 1.8 MiB for the main one in the editor, the server and each
  client. Nobody sees them, and `capture` takes what Metal drew. Each holds one pixel now, and
  Qt finds the size it asked for, so it doesn't paint the window again.
- The text of all settings, 1.7 MB, which Studio read them from as it started.
- React and 1,300 more modules, about 25 MiB. For each place that opens, the editor's, the
  server's and each client's, Studio has a built-in plugin show a dialog that can cancel the
  opening. As in the Windows and Linux build, a few lines stand in for the module that waits
  for it, and give the same answers.

The last of these took the footprint of the editor with an empty place on 7511605 from 119 to
95 MiB, and to 122 instead of 146 after a Solo. In a Solo it was 400 instead of 426, and with
the editor, a server and a player together 605 instead of 679. Game A's editor rested at
585 instead of 608.

Before that, with a small place on 7511605, the editor's footprint at rest was 150 MiB after the start and
203 after a session with edits, pictures, Solo and a server with two players, instead of 182
and 230.

Studio also sets memory aside for more than a test here needs. Three of its own settings
now have the values of the Windows and Linux build: records for 64 players instead of 128,
tables for doubled ids of new instances that start small and grow, and 64 KiB instead of 1 MiB for the
short-lived data of each scheduler. With an empty place, footprint fell from 366 to 348 MiB in
Solo and from 565 to 541 with the editor, a server and a player together. The editor rested at
114 MiB after both tests instead of 122. These footprints, and those in the table below, also had
at most 8 idle web connections, which the Mac no longer has: servers answered too late with it.

## Large blocks that Studio clears

Studio clears many large blocks and then uses little of them, for example the terrain's
grid of 3.75 MiB for each place. Writing zeros makes every page count. For 128 KiB and more
in the allocator's memory, headless clears by asking macOS for fresh pages instead, which
cost nothing until they are used. Bytes at both ends that don't fill a page are cleared as
before.

Other memory may be shared or come from a file, so headless keeps its pages and asks macOS
about them with `mincore`. A page that is private and was never written is zero already and
stays untouched. All others are cleared as before, also when macOS compressed them. This
covers the profiler's buffers and the 2.4 MiB of tables that it clears in Studio's own
program at every start. `mac/tests/footprint.sh` checks the contents, the bytes around them
and footprint for all three kinds of memory.

On 7511605, `rbx perf` in a session of 87 commands made the profiler clear 24.5 MiB of new
buffers. Of these, 12.6 MiB count now, the part it had filled. The session rested at
298 MiB, 205 after opening. With everything above, 120 alternating Run and Solo tests rested
at 189 MiB after opening and at 225, 233, 245 and 255 MiB after 6, 24, 60 and 120 tests,
without a recorder.

## Explorer during Play

When a player receives a new object, Studio can make a second copy of all its properties for
Explorer. Its first request for a parent's children reads the current list from the place.
Rodium waits for that request unless something listens to the parent's children or Studio
already has a copy of the child to update. This leaves the game's objects and events alone.

On the M1 Pro with 7511605 and a place with 62,000 instances, eight seconds into Solo, the physical footprint
fell from 1,389 to 975 MiB. In the same pair of runs with a server and two players, the players
averaged 535 MiB each, down from 1,060. The editor and server together took 864 MiB, down from 880.

## Closing Solo viewports

Studio creates temporary viewports during Solo. The offscreen Qt event loop
left AppKit references to closed views, and Core Animation held their Metal
layers in a pending transaction. Rodium now drains those references and
flushes the transaction when a widget leaves the view table. A pending capture
keeps its own reference to the layer.

On the M1 Pro, both runs used 7511605 with the smaller allocator pages, the
`7d2b1d6db` adapter and the same driver. They alternated 120 Run and Solo
tests at 640 × 360 with a plugin and no explicit captures. Samples came five
seconds after Stop. Peak covers the entire run.

| Physical footprint (MiB) | Test 6 | Test 60 | Test 120 | Peak |
|---|---:|---:|---:|---:|
| Before releasing the views | 473 | 630 | 703 | 1,531 |
| After | 458 | 564 | 604 | 1,424 |

IOSurface mappings grew from 5.5 to 92.2 MiB before the change. After it,
they stayed between 1.8 and 2.8 MiB at all 20 samples. The second run took
490 seconds against 433 and used swap. At test 120, `vmmap` reported 266 MiB
swapped against zero in the first run. Dirty and swapped allocator pages
(VM tag 240) still grew from 213 to 301 MiB in the second run.

In a separate replay, `rbx test --shot` requested 130 seconds of rendering
after a preparatory draw and ten after the screenshot. The longer timer kept
473 MiB of graphics memory in Edit. With the cap at Stop, the graphics charge
fell to 1 MiB. Total footprint after 87 commands and 66 seconds idle fell
from 1,028 to 473 MiB. Both replays had the same seven command failures,
including failed multiplayer captures. The final Solo screenshot succeeded.

Studio also leaves its Metal layer on a view when it releases the renderer, and only
replaces it before it makes the next one. Until then each viewport kept its last three
frames, 10.7 MiB at 1280 × 720. Now a plain layer takes its place as soon as the renderer
is gone, and Core Animation's transaction ends right after it.

On 7511605, four Solo tests with two pictures of 640 × 360 each left three such surfaces
behind, and a picture in Edit three more. Now none is left at rest.

For every texture that changes, Studio also keeps a buffer of half its size to upload from.
Its own `GraphicsMetalTransientDynamicStaging`, which Roblox has not switched on, makes one
for each upload instead and lets it go with that frame. Rodium sets it. While a small place
drew in Edit or Solo, the light grids and the text had kept 18 MiB of such buffers, and four
changing `EditableImage` objects 3 MiB more. Now there are none. In two runs each, 25 pictures
of changing text and images matched exactly and took 95 ms as before.

## Earlier measurements

**The headless footprint figures below can be too low.** This affects the Run,
Solo, idle and peak measurements with commit on demand, including both tables,
the allocation trace and the device simulator comparisons. The missing amount
depends on which pages were reused. The full Studio rows used the default
allocator settings. Resident memory and object counts are separate measurements.

On the M1 Pro, 60 alternating Run and Solo tests used a 640 × 360 local place
and a small plugin without captures. Loading on demand and the cleanup settings
reduced the median physical footprint (`private_mb`) at the start of Run from
702 to 605 MiB and Solo from 800 to 713 MiB. Peak use fell from 1,103 to 812 MiB.
Median Run startup increased from 165 to 535 ms and Solo from 1.26 to 1.66 s.
After five seconds idle the footprint rose from 465 MiB after test 12 to 567 MiB
after test 60.

Later changes release the previous test's input bindings, debugger connections and
streams, and cancel a periodic timer whose service has gone away. Edit commands also
share a single module for their environment. In separate object counts after tests
6, 12 and 18, the number of local debugger connections stayed at one, down from
10, 19 and 28. Two batches of 100 Edit commands left the module count unchanged.

On the matched build a model change asks the language service to clear its cache
on its own analysis thread, as its usual five-minute timer does. In an instrumented
run the number of live `Luau::Module` objects after tests 6, 12 and 18 stayed at two
instead of growing from 8 to 14 to 20. Across 160 consecutive script edits the
count of `DataModelClassUserData` objects held at eight. At idle the status indicator
disconnects callbacks whose message queues have expired. The number of expired
queues at the same three stops fell from 9, 18 and 27 to zero.

The plugin ribbon reuses entries when the previous model has expired. After 12 tests
the ribbon held four entries, down from 20. The largest observed button table held
three, down from 18. Both counts held through test 18. The message bus had 92 live
signals and 25 unused ones after 12 tests. Removing unused signals under Studio's
lock kept the 92 live signals and left no unused ones after tests 6, 12 and 18.
When tests followed one another without an idle pause, 24 unused signals built
up by test 12. Checking the same table on return to Edit kept it at 92 entries
after tests 6, 12 and 18, before the editor went idle.

Opening scripts repeatedly also connected the same Qt listeners to the document
manager. Across 37 script opens, Qt kept one focus listener and one tab listener,
down from 38 of each. Opening, focusing, editing and closing scripts still worked.

Each run below alternated Run and Solo on the same small place, checked
physics, the Solo player and the return to Edit, and measured the physical footprint
five seconds after Stop. Peak covers the first 120 tests in each run. The first
headless run also sampled allocation counters.

| M1 Pro, headless footprint undercounted | Test 6 | Test 60 | Test 120 | Peak |
|---|---:|---:|---:|---:|
| Before those changes | 459 MiB | 595 MiB | 677 MiB | 910 MiB |
| Through `919139864` | 445 MiB | 555 MiB | 606 MiB | 851 MiB |
| After the language cache change | 454 MiB | 544 MiB | 592 MiB | 868 MiB |
| Through `67c7d4ddf` | 465 MiB | 557 MiB | 590 MiB | 865 MiB |
| Through `242f4c544` | 450 MiB | 538 MiB | 588 MiB | 870 MiB |
| Same build, repeat with reclaim on free | 458 MiB | 538 MiB | 575 MiB | 850 MiB |
| Reclaim on allocation | 428 MiB | 484 MiB | 503 MiB | 747 MiB |
| Full Mac Studio, offscreen | 2,543 MiB | 2,925 MiB | 3,127 MiB | 3,708 MiB |

The full copy kept Studio's executable code (all 143,760,788 bytes of `__text`
matched the installed version), plugins, renderer and allocator defaults. It used
the same private home and request bridge, an ad hoc signature and Qt offscreen.
Median Run and Solo startup took 319 and 1,217 ms in that copy, compared with
551 and 1,771 ms in the second headless run.

Both grew. The run through `67c7d4ddf` continued to 180 tests in 545 seconds.
It reached 623 MiB idle and peaked at 882 MiB. Of the 158 MiB increase from test 6
to test 180, 150 MiB was in dirty allocator pages (VM tag 240), including free
space on partially used pages. Median Run and Solo startup took 537 and 1,688 ms.
After the ribbon and message bus changes, dirty allocator pages accounted for 124 of
the 138 MiB gained from test 6 to test 120. The smaller tables made little difference
to the total.

The last two headless runs differed only in `MIMALLOC_PAGE_RECLAIM_ON_FREE`.
With `-1` instead of `1`, a worker freeing a block at Stop leaves an abandoned
page available to the next worker that needs it. At test 120, dirty allocator
pages fell from 236 to 179 MiB. Resident memory, including shared and reusable
pages, fell from 1,369 to 1,227 MiB. Both runs took about 369 seconds.
These runs do not establish an upper bound or measure an interactive session.

In a later pair of 60 tests, sharing one heap for medium allocations over 1 KiB
and purging unused pages immediately reduced median active footprint from 565
to 526 MiB in Run and from 689 to 642 MiB in Solo. Peak footprint fell from
764 to 700 MiB. Five seconds after the last Stop, footprint fell from 497 to
454 MiB and resident memory from 1,222 to 1,158 MiB. A repeat measured 459
and 1,158 MiB respectively.

In the repeat, footprint grew 52 MiB between tests 6 and 60. On dirty allocator
pages, allocated blocks grew by 6.4 MiB and free space by 44.6 MiB, while headers
and padding shrank by 0.9 MiB. Of the extra free space, 40.6 MiB was on pages
for blocks up to 1 KiB. At test 60, 93 of the 95 MiB free in those size classes
was on pages that still held live blocks. The count excluded reusable pages
and left about 2 MiB of growth unaccounted for.

On 7511605, a trace between stops 6 and 60 counted 149,468,493 allocations
and resizes requesting 52.84 GiB. It matched 146,300,624 to a free or resize.
It inferred 3,090,041 more releases from address reuse. Of the 77,828 remaining
records, 62,429 matched occupied slots totaling 12.4 MiB at the last stop.

Footprint grew 48.4 MiB with the recorder loaded. Free space on dirty,
non-reusable allocator pages grew 43.2 MiB, including 10.5 MiB on pages for
48-byte blocks. The surviving allocations included telemetry attributes,
HTTP history strings and 81 engine contexts. The trace cannot tell which
blocks will be freed later.

On 7511605 the full offscreen copy again kept the installed executable code
(143,766,928 bytes of `__text`). The same 120-test workload gave these results.

| M1 Pro, 7511605, headless footprint undercounted | Test 6 | Test 60 | Test 120 | Peak |
|---|---:|---:|---:|---:|
| Rodium through `72e690439` | 448 MiB | 591 MiB | 665 MiB | 1,451 MiB |
| Full Mac Studio, offscreen | 2,582 MiB | 2,992 MiB | 3,215 MiB | 3,724 MiB |

In that run, Solo queued six texture requests that started Metal even without a capture.
At test 120, the headless process still had 88.5 MiB of dirty IOSurface pages.
Studio installs a plain layer between rendering sessions. Rodium then reused
one Metal layer per viewport when drawing resumed. Across 12 separate draws
at 640 × 360 with zero linger, IOSurface memory held at 1,824 KiB instead of
growing from 1,824 KiB to 21.4 MiB. Since then the layer goes with the renderer,
as "Closing Solo viewports" describes.

With allocator decommit enabled on both sides, fetching the six CoreScript
images through ContentProvider cut the peak before the game's first preload
from 1,001 to 851 MiB. Two seconds into Solo, the graphics ledger fell from
106 MiB to zero. At seven seconds the process used 817 MiB versus 828 MiB.
The game's own preload started Metal and reported the same successes and failures.

Game A preloads 712 hidden image labels. With ContentProvider fetching them,
the median footprint eight seconds into Solo fell from 2,553 to 1,853 MiB
on the M1 Pro with 7511605. Three starts on each build averaged 4.21 and
4.12 seconds respectively. Most of the saving is during startup. Once Studio
released the idle renderer in a longer run, the gap narrowed to 38 MiB.

As on Windows, one read-only copy of Studio's patch scripts (81 MiB) lies
beside the engine in `patch-text.pack`. Studio still reads and checks the original
file. Text that matches byte for byte uses the mapped copy, which engines share and
the system can drop and read again, so the footprint leaves it out. In a pair of
runs of the same build with and without the file (Solo, Run, Solo on a small place,
two seconds into each test), footprint fell from 817 to 713 MiB, 594 to 496 and
846 to 733. The peak fell from 922 to 812 MiB.

On Mac the same pack includes the scripts of the built-in tools shipped with
headless. On 7511605 this adds 1,715 distinct scripts and 4.8 MiB at install
time. In four runs of an empty place, two with the extra scripts and two
without, mean footprint fell from 156 to 149 MiB in Edit and from 464 to
459 MiB in Solo. Across the editor, server and two players it fell from 1,178
to 1,154 MiB. Both play measurements were eight seconds after startup.

Each test reads the script section of the original patch, 18 MB that unpack to 91.
The pack also has this section with a short mark for each script. Once the size
and checksum match, Studio reads this smaller section. The string reader expands
marks only when its input points into the mapped pack. A task may change workers
between strings. Tracking the reader by thread let unexpanded marks reach Luau
in 7 of 20 Solo tests with 20,000 parts added to a city of 20,000. Both sides
still counted all the parts. With the input check, 20 of 20 loaded the scripts
and counted the parts.

Each copy of the place that a test makes had all of Studio's own scripts in it, 58,000
with their folders. As in the Windows and Linux build, 4,058 of the folders and modules
now wait in `patch-tree.pack` until something looks into one, and the engine's own reader
adds what belongs there before the answer. That covers what scripts can call, the engine
where it asks for a child by its name or goes through all children, and the total of
instances. If the patch isn't the one that was taken apart, Studio reads all of it. One
difference is left, as there: when one of Roblox's own scripts calls `game:GetDescendants()`,
the list goes without what waits in CorePackages.

With an empty place on 7511605, footprint ten seconds into Solo fell from 400 to 366 MiB,
and the editor, a server and a player together from 605 to 565. The server alone went from
173 to 141. Starts took as long as before. With the rights of Roblox's scripts, 966 lookups
of all kinds (paths, searches, clones, queries, events and moved or destroyed folders) on
the server and the client gave the same answers with and without the file, and all 56,019
instances were there in the same order.

Studio's six edit tools (Select, Move, Scale, Rotate, Transform and PivotEditor) bring
libraries of scripts too, which every editor and every Solo loaded whole. Their packages now
wait in the same file until a script of the tool looks into them, and only a few are read
as a place opens. An empty place rests 2.6 MiB lower. Clicking, dragging and undoing with
each of the six tools gave the same answers in Edit and in Solo as without it.

Each test also made its own LanguageService, with the types of the whole API and a
copy of the game's tree, because Studio's hidden script editor sends every new test
its size limit for large files and the service keeps that number. Rodium holds the
number until a script is opened or something else uses the service, and then hands it
over. On the same place and build, footprint two seconds into each test fell from 737
to 628 MiB, 513 to 407 and 749 to 643, and the peak from 827 to 679 MiB. Opening,
editing and closing a script during a test gave the same answers in both, and cost
70 MiB from then on in the lighter one.

In Edit, Studio loads those types for its command bar as the place opens and then
type-checks every script, keeping the result for its editor. Rodium waits with
both until a script is opened, a plugin registers an analysis callback or Studio's
flag for ScriptDiagnosticsService is on. Studio's first pass also sets the place's
type solver, the old one if a script is strict and else the new one, and headless
still does that at the same moment. Changed scripts stay on Studio's own list, so the
first real pass covers all of them. On a place with 400 scripts, footprint at rest
fell from 707 to 245 MiB, two seconds into Solo from 1,021 to 560, and the peak from
1,056 to 586 MiB. A callback still saw all 400 scripts, Studio found the same 714
warnings in them, and opening, editing, updating and closing one gave the same
answers. From the first callback on, Studio analyzes as always, because its pass
after each test is also what frees the types of the last one. Edit then holds
715 MiB against 734.

Roblox's interface leaves 28 MiB of dead modules in a client's script heap, which
Studio's collector clears only much later. Collecting them all at once shrank that heap
from 104 to 78 MiB, but not the footprint. The free blocks lay between live ones, and
only whole 16 KiB pages can go back to macOS. What lay between them were mostly the stacks
and lists of calls of the threads that Studio starts for each of 18,000 modules, and that
nobody needs once the module has run. A finished module's thread now gives both back at
once, so that the next module gets the same blocks.

What a script made and destroyed can be large, and stays until the collector reaches the
last handle to it. The collector only looks at how much scripts hold themselves. So during
a test, headless goes through a place's scripts once the loading has paused for a step,
again five seconds later and whenever the process has grown by 16 MiB, at most a
millisecond in each step. The allocator then gives back what became free, which takes one
to three milliseconds beside the game, and so do the stacks of Studio's tasks that none
runs on, 350 of 16 KiB ten seconds into a test with an empty place.

Luau never moves a block, so what stays lies on more pages than it needs, 27 MiB in a player
with an empty place. After each such pass, and at rest, headless puts the fullest pages of
each size first and has Luau move what tables hold and the stacks of waiting threads there
from the emptiest ones. That is what Luau does itself when a table or a stack grows, and it
only happens between two steps, while no script runs.

Studio keeps the records of connections to events in pools of 60,000, 6.1 MiB, and never
gives one back. A pool that is full once stays that large. The records now come from the
allocator, whose blocks have the same sizes and go back.

A server watches seven events of each GUI object for a listener, and six more of each
button, so that it can ask the players for them. As in the Windows and Linux build, that
watcher now starts when a script first listens to the event.

The texts of Roblox's own interface, 1.8 MB for 1,605 entries, became a table of 4.3 MiB in the
server and in each client, though few tests ever ask for one. The table is now read from
Studio's file, which is mapped anyway, when something first asks for an entry, a translation
or its contents. Scripts find the table as before, and hear of no change when that happens.

For each player, the server and the client keep eight lists of 208 KiB with statistics about
what they send, and fill them all with the same values. These now share pages until something
is counted there, which saves 1.8 MiB on each side.

Together with the smaller undo history and the sizes of blocks above, these changes gave
the following footprints on 7511608, in MiB, ten seconds into each test, without a picture.
The parts of the server test are the editor, the server and one player.

| Place | | opened | Solo | server test | at rest afterwards |
| --- | --- | --- | --- | --- | --- |
| Empty | before | 104 | 416 | 629 (136, 176, 317) | 131 |
| | now | 85 | 304 | 472 (108, 109, 254) | 106 |
| Game A | before | 607 | 1,720 | 2,129 (657, 736, 737) | 650 |
| | now | 464 | 1,414 | 1,668 (505, 537, 627) | 501 |

"Before" is the build without this section's changes to undo, sounds, texts, tools, scripts and pages.
It also still started Metal for the view selector as a place opened, 7 MiB in the empty place and 20 in
Game A. With two players, the server test in Game A went from 2,896 to 2,366 MiB. Loading and the
rest of the Mac move these numbers by 10 to 50 MiB from run to run in Game A.

The device simulator still sets the resolution, orientation, insets and input
devices. Rodium skips the pictures of the phone case and on-screen keyboard
that Qt draws outside the Metal layer. On the M1 Pro, two runs through three
devices, five captures and one Solo test rested at 443 and 444 MiB instead of
549 and 566 MiB. All 20 readings matched, including the plugin's mouse targets,
the player's safe area and typed text. Four 640 × 360 pictures matched exactly.
In iPad portrait, 23 to 106 pixels differed by at most two channel levels out
of 255. The two runs without the pictures also differed by that much.

**Published places.** Mac Studio offers a script no way to publish to another place or to switch Team Create. Rodium gives
the open place the numbers of the one to replace (`SetUniverseId`, `SetPlaceId`), presses Studio's own Publish button and gives
back the numbers it had. An older version keeps the new ones, and first goes to a temporary file, because Studio sends nothing
before that. Team Create is switched in Studio's own window for it, by the names of its Qt methods.
