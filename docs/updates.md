# How Rodium keeps itself up to date

Roblox can stop accepting the previous Studio within hours of a release. On 30 December 2026 it began refusing
0.751.0.7511605 about an hour after 0.751.0.7511608 came out. So Rodium looks for newer copies of Studio and for newer
releases of itself, on Windows, Linux and the Mac. It fetches them while a place is open, tries them, and takes them at the next start.

- When you open a place and the last look is over a day old, it looks at a small signed list, `feed`, on this repository's
  releases page. The Mac does this together with the look for a newer Studio. It sends nothing about you. A newer release is
  loaded at low priority, and a load that was cut off goes on where it stopped.
- On Windows and the Mac it also looks when an open or the sign-in fails, at most once in five minutes, because a newer release may
  have the repair. Your copies of Studio stay as they are. On Linux the look never depends on an open that works.
- On the Mac such a repair keeps one verified Studio download beside the current copy, so further attempts do not load the 600 MB
  again. Each trial checks Roblox's signature and the version once more, and the download goes when its copy of Studio is replaced.
- The new release then runs `--try` by itself. It edits a temporary place with Luau, saves it as XML and binary, opens the binary
  in a fresh engine, runs Luau on the server and the client in Play Solo, stops, and checks for the edit. Only a release that passes
  takes over, at the next start. Otherwise the one that works stays, says so in the `output` of the next `open`, and tries again
  another day.
- Places that are open stay in their engine. Settings and the sign-in are not part of a release and stay where they are.
- Without a network, with a list that is not ours, or with less than 3 GB free, everything goes on as it is.

Nothing runs in the background when no place is open, except for a look that has begun, which finishes.
`rodium --version` says which release works. A program that you compiled yourself has no number and never looks for releases.

## Upgrading from 5.2.1 or earlier

Open a place as usual. The previous repository address redirects to the same signed releases.
After a successful check, the next session runs Rodium. Existing commands, agent settings and
sign-ins still work. The installer also updates an existing copy in place. On the Mac an older
installation may keep its files under `~/.headless-studio` with `~/.rodium` pointing there.

If no place opens any more with 5.2.2 or earlier on Windows or the Mac, run the [installer](../README.md#install) again. Those
releases look for a newer one only after an open that worked. Your settings and the sign-in stay.

## How it works

The release you installed stays as it is, and its folder may be read-only. Newer ones lie beside each other in

| System | Folder |
|---|---|
| Windows | `%LOCALAPPDATA%\ReniumStudio\builds-headless\N` |
| Linux | `~/.local/share/renium-studio/builds-headless/N` |
| Mac | `~/.rodium/builds-headless/N` while it is loaded, then `~/.rodium/studio-*` with the link `now` |

N is the internal build number in `build.txt` beside the programs. Files in the folder say how far a release is: `ready` when it is complete and has
a copy of Studio, `tried` when its trial began, and `worked-headless` when it passed. Whichever release is started gives way to the
newest that passed. Of the older ones the last stays, without its copy of Studio.

Source paths below are relative to [`src`](../src).

| | Windows | Linux | Mac |
|---|---|---|---|
| Who looks and tries | `rodium`, `crates/renium-headless/src/installed.rs` | the starter outside of Wine, `linux/renium-headless.sh` | `rodium`, `crates/renium-headless/src/mac_studio.rs` |
| Who loads and checks | `crates/renium-fetch/src/update.rs` | the same code in `renium-setup update`, `linux/launcher` | the same code |
| What is loaded | the programs, about 12 MB | the programs and, when it changed, the rest of the package, about 53 MB | the kit, about 11 MB |

On Linux a release with another Wine cannot be tried beside an open place. From 5.3.0 on, the starter waits in the background until the last
session and its Wine have ended, and then tries it without another start. A start during that switch waits for its result. When the trial
fails, the old Wine is put back at once. Starters before 5.3.0 try such a release at the next start with nothing open, which makes that one start slower.

**The list** has an Ed25519 signature in its first line, then the newest release with the oldest Studio it works with, and name, size and
SHA-256 of each part. It counts only when one of the keys in `crates/renium-fetch/feed.txt` signed it and every part has its size and
sum. An old list played back by somebody else can hold a release back, never bring an older one. Whoever controls the place where the
files lie can do that much, but cannot change them.

## When Roblox brings out a new Studio

About once a week. Rodium never touches the check with which Roblox refuses an old Studio; it gets a newer Studio or a newer release of itself.

**Which Studio a start takes**, the first that this release can make a complete copy of:

1. the newest copy that is ready; that is every start but the first,
2. on Windows and the Mac the installed Studio,
3. the one this release was proven with (`studio.txt`). Roblox still hands it out by the name of its folder: on
   25 December 2026 seven older weekly builds came from there, down to 0.746.0.7461269,
4. Roblox's newest.

When the first start took the proven one and Roblox has a newer one, that is made ready while the person works, for the next start.

A copy is made in a folder of its own, `next-…`, beside those in `engine`. The one it replaces goes only when it is whole, so a preparation that breaks off,
with the PC or on a file somebody holds, leaves the person the engine they had. What is left over is deleted once a place is open, because that takes
minutes on a busy PC. Only when the disk has no room for two copies does the old one go first.

A copy is complete when `renium-prep` recognized everything of ours in it: about 100 places in the engine. On Windows and Linux
Rodium prepares a new Studio without reading the editor's own windows. If its engine ends before a place is open, the copy before goes on,
or the proven one.

**How the places are found again.** Most rules start from a text or a class of the engine. For what has neither, and for every rule
that fails, `crates/renium-prep/src/luau/known.bin` has the functions of the proven Studio: what each instruction does, without the
addresses and registers that every build deals out anew. A function of the new Studio is the one that does the same and calls the same.
For a field that can move, the preparer reads its offset from the matching instructions.
It leaves out parts whose layout the backend cannot use. On the Mac `mac/headless/layout.txt` does this for
`layout.py` using reference addresses from 0.751.0.7511598. The table shows the results from December 2026.

| Studio | Windows engine on Windows and Linux | Mac engine |
|---|---|---|
| 0.751.0.7511587, .7511598, .7511605, .7511608 | all | all |
| 0.750.0.7502041 | all | all |
| 0.749.0.7491426 | view fits, 26 omissions | view fits, 17 omissions |
| 0.748.0.7481526 | view fits, 33 omissions | view fits, 30 omissions |
| 0.747, 0.746 | view fits both, 51 and 52 omissions | view fits 0.747.0.7471481, 40 omissions. 0.746 untested |

The Windows column counts the groups the preparer reported missing after scanning each program,
including groups of fixes. All nine programs yielded the required Luau and headless view locations.
Preparing all four 0.751 programs gave byte-for-byte the same rules as before.
For 0.750 the preparer found the older font loader and line layout, the three mesh calls that
engine uses and the positions of its GUI and material fields. Only 0.751.0.7511608 was run
as an unfamiliar Studio on Windows and Linux.

The Mac column counts the distinct omissions reported by `layout.py`. Each can cover several
related changes, grouped differently from Windows. On all eight arm64 programs, the packaged
and development preparers made identical edits and kept all 19 methods of the headless view.
The smaller allocation pages fit all eight. Both versions of the allocator passed separate
tests on the Mac for size, alignment and freeing memory from another thread.
On the Mac, checks with Studio 0.751.0.7511608 included undo and redo, localization,
dragging, text measurements, pictures, two play sessions, saving, reopening and shutdown.
We also tested the older font path on that build. When Roblox refused 0.751.0.7511605,
Rodium 5.2.2 prepared 0.751.0.7511608 and continued the same open, once from the installed
app and once by downloading it from Roblox with no cached copy. Both passed Play Solo,
capture, XML and binary saves and reopening the saved edit after a restart. A truncated
download left the working copy selected and the next open reported the failure.

On the Mac, even with Studio's normal graphics, Rodium still handles sign-in renewal and gives each session its own signal
to end a test when it recognizes those parts of Studio.

To run scripts it needs Luau's state, a thread's identity, API functions and `require`.
The rules found them in all nine Windows programs. The table can also supply them except for
the identity. If both fail, Rodium cannot use that Studio.

It also needs the 24 places around Studio's view (the first of the `SETS` in `known.rs`).
Without them it ends and says so.
In an earlier test, the engine still opened, ran and saved a place with 95 optional parts missing at once.
Most of those omissions cost memory or time. Where the engine cannot hear that a script waits for a font,
an image, a picture or a video, it draws one picture a second. Without the plugin panel lookup,
a panel that was never open cannot be opened by its name.

On Windows and Linux the preparer also finds the fixes listed in `crates/renium-prep/src/luau/fixes.rs`.
Each needs a whole group of functions, calls and fields. If they disagree, the preparer leaves
the group out and lists it in the manifest's `missing` under `render.fixed`. Rodium reports
missing groups on standard error. Some prevent crashes during Play or Stop, so opening a place alone
cannot show that a new Studio works. The backend still recognizes the two proven Studio programs
when an older manifest lacks these locations. The preparer separately reports when it kept
Studio's own allocation sizes because it did not recognize the allocator.

Nobody has to be there for any of this:

| | Windows and Linux | Mac |
|---|---|---|
| A newer Studio, complete | prepared and tested while a place is open, taken at the next start | prepared and tested after an open, then selected for the next start |
| A newer Studio with something unknown | noted (`studio/unfit`, Linux) and not tried again by this build | the same |
| Roblox refuses the copy during `open` | load and test a newer copy, then continue the same `open` if it passed | fetch Roblox's newest if it is ahead of the installed app, otherwise try the newer installed app |
| The engine ends before it ever opened a place | back to the copy before, else the proven one | the same |

We tried these cases on 31 December 2026 by holding a Studio back and then offering it as the new one. Roblox has not
released a newer Studio to everyone since, so the first real one is still to come.

On Windows and Linux this recovery also works during `--sign-in`. Studio can ask for a restart or simply tell
the editor it is out of date and exit normally. Only a managed copy can change. A `--bundle` supplied by the
caller stays on that copy and reports the failure.

A copy whose engine has opened a place has the file `.renium-worked`; only then does the one before go. One that never did has
`.renium-unfit`. In the native Mac package each `studio-*` folder has its own prebuilt adapter
and preparation tools under `kit`. The `now` link selects the current copy and `home` keeps the
sign-in for all of them. Running a [new archive](mac.md#installing-it) prepares its copy
before switching, even when both builds use the same Studio version. After an open, the native
Mac package checks for a newer Studio at most once every five minutes. It can fetch and prepare
Studio without Xcode, and try a newer kit of ours. Both
background paths run the same `--try` check before changing `now`. All three systems
test a Studio update on its own, without letting an older copy answer for it. A failed
trial leaves the working copy selected. If Roblox refuses that copy too, the open reports an error.

When support is partial, `open` includes a warning in `output`. On Windows and Linux, `status`
also lists the `missing` rules. If preparation rejected a newer Studio in the background,
the next `open` explains why it kept the old copy.

**Checking Studio on GitHub**

[Check Roblox Studio](../.github/workflows/studio.yml) asks Roblox for the public Windows and Mac versions about every 90 minutes.
Windows and Linux take the same offer. Each system gets a check when its Studio offer or its package in the latest
Rodium release changes. If one Roblox channel is unavailable, the run fails but checks on the other continue.
**Run workflow** in Actions tries all three again, even if the versions have stayed the same.

Each runner checks the download's SHA-256, prepares that Studio with the published tools and runs `--try` in a fresh
profile. A missing rule, a switch to another Studio or a failure to reach the signed-out message fails the job.
There is no account on the runner. Opening a place, saving and Play still need the signed-in release checks.
Only the versions and public download details go into the small Actions artifacts that record the results.
The next automatic run retries a failed check. After two failures, that system stays red on GitHub.
It reports the previous failures without running Studio again until the first failure record expires
after a day. A new Studio or Rodium package gets tested on the next run.

If an automatic check fails, the workflow opens an issue and mentions the maintainer. The issue lists
the systems and versions that failed, when available, and links to the run. If the workflow can't start
the next check, it opens a separate issue. Neither alert repeats while its issue is open. Close each
issue once resolved. A manual run reports its result in Actions only.

A push to `main` starts the checks and the timer. The [timer workflow](../.github/workflows/studio-timer.yml)
runs on the `studio-timer` branch so the checks on `main` can finish and show their result. Keep that
file on both branches, with a separate commit on `studio-timer`. It calls the workflow on `main`.

GitHub waits on the `studio-interval` [environment timer](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments#wait-timer)
without occupying a runner. Then the `next` job starts another check on `main`, even if the last one failed.
Keep the timer set to 90 minutes. If less than an hour has elapsed the job stops to prevent rapid restarts.
As a backup, a schedule requests a run every two hours. [GitHub can delay or drop scheduled runs](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#schedule)
and disables the schedule after 60 days without repository activity. Re-enable it in Actions.

**Investigating a Studio that did not pass**, for example 0.751.0.7511608:

1. Fetch it: `renium-prep fetch DIR --only version-0f7d2691d8c34f57 0.751.0.7511608`.
2. `renium-prep prepare` says what it does not know, if anything: "not found in Studio ...: render.headless". The lines above that say why.
   `renium-prep known DIR compare` lists what the table finds again there, and `layout.py STUDIO FINDER` what the Mac's lacks.
   Check any `render.fixed` gaps before updating the reference table. A new Studio does not need a new digest in the backend.
   On the Mac, unpack the [package](mac.md#installing-it) built for the previous Studio.
   Run `bash rodium/prepare.sh NEW_FOLDER /path/to/RobloxStudio.app` with the new Studio, then run the
   request suite with that folder. This exercises the prebuilt adapter and `view.dat`. A source build reads `view.mm`.
3. Change the line in `studio.txt`, and for the Mac that in `mac/headless/studio.txt`.
4. Once everything is found, write the table anew, so that the distance to the next one stays short: `renium-prep known DIR OLDER_DIR...`,
   where values that only an older Studio shows clearly come from those. For 7511608 three constructors looked alike. The two
   intern pools were identified from `render.intern_tables` and supplied explicitly with
   `renium-prep known DIR_7511608 DIR_7511605 intern.texts=1444a0:d1 intern.values=1443c0:d1`.
   To add the convex hull functions to an earlier table, append
   `hull.make=8ba3a40:30 hull.voxels=8ba3a70:1 hull.points=32d06c0:1 hull.shape=32d5f30:1 hull.compute=4138ef0:1`.
   For terrain regions and property changes, append `region.terrain=b364d0:1 region.cells=51d7500:1 instance.changed=34228d0:1`.
   For style links and contacts, append `style.moves=d68000:1 style.base=349fac0:1 touch.pair=b27a40:1 touch.part=b2d660:1 touch.terrain=b2dbc0:1`.
   For drag detectors, append `drag.part=730fd40:1 drag.ui=7301b60:1`.
   The Mac's needs that only when a week brought much change:
   `layout.py --write`, with the addresses in `view.mm` moved to the new Studio.
5. The same proof as for a release, with the real engine. 0.751.0.7511605 passed it on 25 December 2026, and nothing had to be changed
   for it.

## Making a release

Since 5.1.0, releases use `MAJOR.MINOR.PATCH`. For example, Rodium 5.3.2 has tag `v5.3.2`.
Releases 1 through 5 keep their original names. To let those installations update, the signed list carries both
`version` (the public name) and `build` (the integer in `build.txt`). All programs come from one commit.

For `N` use `MAJOR * 1000000 + MINOR * 1000 + PATCH`, so 5.1.0 uses 5001000. Minor and patch each fit in
three digits and the build must fit in an unsigned 32-bit integer.

Run the following commands from [`src`](../src).

1. Build the programs of all three systems: [building.md](building.md), `linux/build.sh`, and on a Mac `BUILD=N bash mac/headless/package.sh`.
2. Pack them on Linux or a Mac, with the oldest Studio that this release works with:

       python3 release/release.py pack OUT 5.1.0 0.751.0.7511608 --windows DIR --linux DIR --mac KIT.tar.gz

3. Sign the list where the key is, and nowhere else: `python3 release/release.py sign OUT KEY.pem`. Without `feed` nobody's
   copy takes the release.
4. Upload everything in `OUT` except `list` as one GitHub release and mark it as the latest. Copies that are installed ask
   `releases/latest/download/feed`.

**Taking a bad release back:** mark the one before as the latest again. Nobody else gets the bad one. Whoever has it already gets the
next one, so bring that out soon.

**The keys.** `crates/renium-fetch/feed.txt` has the public halves of two. The second is the spare, kept somewhere else, for
when the first is lost or stolen: sign with it, and take the first out of `feed.txt` for the next release. Without both keys no
installed copy can be updated any more.

## What was tested

From 31 December 2026 to 2 January 2027. The first eighteen rows are real updates, which came from GitHub to installed copies with a place open, the last
three of them to copies that had missed releases. The others are from releases packed and signed as above, and a server on the test machines that answers
as GitHub does, redirects included:

| | Windows | Linux | Mac |
|---|---|---|---|
| Release 1 updates itself to 2 from GitHub | 23 s after the place was open | 24.5 s after the place was open | 36 s after the place was open |
| Release 2 updates itself to 3 | 17 s | 26 s | 35 s |
| Release 3 updates itself to 4 | 21 s | 25.5 s | 35 s |
| Release 4 updates itself to 5 | 25 s | 30.5 s | 40 s |
| Release 5 updates itself to 5.1.0 | 27 s | 33.5 s | 48 s |
| Release 5.1.0 updates itself to 5.2.0 | 28 s | 31 s | 36.5 s |
| Release 5.2.0 updates itself to 5.2.1 | 24 s | 34.5 s | 35.5 s |
| Release 5.2.1 updates itself to 5.2.2 | 24 s | 26.5 s | 37 s |
| Release 5.2.2 updates itself to 5.2.3, now with Play in the trial | 23 s | 29 s | 38 s |
| Release 5.2.3 updates itself to 5.2.4 | 23 s | 29 s | 38 s |
| Release 5.2.4 updates itself to 5.2.5 | 24 s | 30.5 s | 38 s |
| Release 5.2.5 updates itself to 5.2.6 | 24 s | 29.5 s | 37.5 s |
| Release 5.2.6 updates itself to 5.3.0, which has another Wine | 29 s | loaded beside the open place and tried at the next start, which had its place open after 37.5 s | 37 s |
| Release 5.3.0 updates itself to 5.3.1 | 29 s | 37.5 s | 35 s |
| Release 5.3.1 updates itself to 5.3.2 | 29 s | 35.5 s | 39.5 s |
| Release 1 updates itself straight to 3 | 19 s | 28.5 s | 35 s |
| Releases 1, 5.1.0 and 5.2.0 update themselves straight to 5.2.2 | 50 to 57 s, all three at once | 27 to 32 s | 33 to 36 s |
| Releases 1 and 5.2.2 update themselves straight to 5.2.4 | 35 to 37.5 s, both at once | 30 to 35 s, both at once | to 5.2.5 in 36.5 s, from the test server |
| The installer on a system that has never had it | 4 s, then 35 s to load and prepare Studio | 2 s, then 35 s to load and prepare Studio | 112 s with Studio |
| A newer release while a place is open | found, loaded, prepared and tried in 20 s, the load cut off once on the way. The open place answered within 40 ms all the time | found, loaded, prepared and tried in 28 s. The open place answered within 22 ms all the time | the same in 37 s. The open place answered within 0.43 s |
| The next start | the new release, with what the old one had saved, after 2 s | the new release, with what the old one had saved, after 2 s | the same, after 5 s |
| The installer when the connection is lost | loads again | goes on where it was | goes on where it was |
| The installer when a file is missing (404) or was changed | says so, and what is installed stays as it is | the same | the same |
| The installer killed during the download | what is installed stays as it is, and the next installation removes what was left over | the same | the same, also when killed while it prepares Studio |
| The installer killed while it changes the files | the command can be missing until you install again. Studio's files and your settings stay | the same | |

The installer ran on a new Windows 11, the updates with a signed-in account on Windows Server 2025, which is built on the same
Windows. A new release that was damaged on the disk after it had been loaded failed its trial there: the place opened with the old
one, and said so.
