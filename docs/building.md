# Building Headless Studio

From the repository root, enter the [source directory](../src) before running any build or test command.

    cd src

## Windows and Linux

On Windows 10 or 11, 64-bit, with [Rust](https://rustup.rs) 1.100 or newer and the C++ tools and Windows SDK of Visual Studio 2022:

    cargo build --release -p renium-prep -p renium-headless
    cargo build --release --lib -p renium-backend

`target\release` then holds `renium-prep.exe` (makes the changed copy of Roblox Studio), `renium-headless.exe` (what people start) and
`renium_backend.dll` (our part inside the engine). They can be compiled on Linux, too, with clang-cl, lld-link and the headers and
libraries of the Windows SDK. Keep the three together. Started like this, without `build.txt` beside them, they never look for
a newer release of Headless Studio.

Linux runs the same Windows programs in a Wine of our own: [linux.md](linux.md#building-the-package).

## Mac

On Apple silicon, with Rust, the Xcode command line tools and Studio installed: `bash mac/headless/package.sh`. See [mac.md](mac.md).

## A release

`release/release.py` packs the programs of all three systems into the files that people download, and signs the list that
installed copies ask for updates: [updates.md](updates.md#making-a-release). `release/libraries.py` writes the licences of
the Rust libraries inside, and checks that none is missing.

## Before changing code that `rbx` uses

On Windows and Linux under Wine, `rbx` checks parts of the loaded Studio against the executable.
A change anywhere in a history listener can make `terrain --push` fail. If attribute observation fails,
an unchanged `rbx ps` can still succeed but has to export the place again. With a change in the service
reader, large pushes go through the plugin: 4.1 to 4.9 s instead of 2.6 to 4.6 s for 22,502 instances.

For Studio **0.751.0.7511608**, compare the bytes you plan to change with these ranges before building.
Each pair is a hexadecimal RVA range, including the start and excluding the end. For example, the call at
`4c146d5` is part of the checked history listener at `4c14610`. To redirect a call that lies in a range, use
`frame::redirect_from`. It changes what is called instead and knows the call by its return address.

| Operation | Ranges |
| --- | --- |
| Attribute observation | `b84140..b84391`, `ce1ca0..ce1dcd`, `42c0ef0..42c114d`, `42c1620..42c1666`, `42c1b70..42c1cc4`, `42c2540..42c26e7`, `42c26f0..42c27db`, `4c10210..4c107a1`, `4c11d20..4c12149`, `4c12150..4c121e1`, `4c18da0..4c18df2` |
| History | `3415cd0..3415cdc`, `4c12670..4c12af1`, `4c143e0..4c14607`, `4c14610..4c14a1f`, `4c14a20..4c14e2e`, `4c15370..4c15653` |
| Terrain observation | `51d51f0..51d52d9` |
| Service reader | `3419980..3419a24`, `350f6f0..350f774`, `4aff0b0..4affe8c`, `4b02af0..4b05223`, `4b063c0..4b064cf` |
| Task submission and snapshots (first 64 bytes) | `817b90..817bd0`, `8e6e60..8e6ea0`, `c0d480..c0d4c0`, `3433700..3433740`, `42b4780..42b47c0`, `4aeaed0..4aeaf10` |

They were read with rbx 0.7.8 from 7511605 and found again in 7511608 by comparing the code. After a build,
`rbx native-probe --pid PID` on the running engine shows what 0.8.0 or a later version thinks of it: only
`fpsUnlock` and what needs a Studio window may be `degraded` or `unsupported`.

For another build, run `rbx native-probe --studio PATH`, where `PATH` points to the test copy of
`RobloxStudioBeta.exe`. The JSON for `attributeObservation` lists start RVAs under `validatedFunctions`.
Use the function bounds from that executable. The history report gives `author` and `finishRecording`
as virtual addresses, so subtract the image base to get RVAs.
It omits the listeners, which `rbx` finds through the ChangeHistoryService tables. Other checks,
including property accessors, depend on the operation and the place.

After a terrain push, repeat `rbx ps` without changes and compare it with `rbx l "return 1"`.
Check that the trace shows reuse of the baseline after the first push.

## Tests

    cargo test
    cargo clippy --workspace --all-targets

They need neither Roblox Studio nor an account. With a signed-in engine, `crates/renium-headless/tests` has the request suite
(`requests.py`), plugins (`plugins.py`), physics against ordinary Studio (`physics/physics.py`) and the example of the documentation
(`example.py`).

To find out who still uses memory that was freed, build the library with a detector and let the other tests run with it:

    cargo build --release --lib -p renium-backend --features wreck

It overwrites whatever the engine or we free, so that a later read crashes at once, and the crash's report names the block, its
class and who freed it. Later writes and second frees are listed in `wreck-PID.txt` in the folder for temporary files. The engine
then starts more slowly and takes about 200 MB more. The switches are described at the top of `crates/renium-backend/src/wreck.rs`.
