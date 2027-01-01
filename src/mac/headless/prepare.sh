#!/bin/bash
# Make a local, background-only engine beside its private home. The installed app
# keeps its signature, its file and URL associations and its sign-in.
# A first install takes the installed app, or loads the Studio in studio.txt when the
# adapter lacks something in the installed one. Rodium calls it with RENIUM_REFUSED, the
# version that Roblox no longer accepts, and RENIUM_UNFIT, those that do not work here.
set -eu
umask 077
here=$(cd "$(dirname "$0")" && pwd -P)
host=$here/rodium
[[ -x $host ]] || host=$here/renium-headless
if [[ $# == 0 && -f "$here/release" ]]; then
    exec "$host" --install
fi
dst=${1:?usage: prepare.sh NEW_FOLDER [RobloxStudio.app]}
named=${2:-}
app="$dst/Studio.app"
out="$app/Contents"
mkdir "$dst"
mkdir -p "$out"/{MacOS,Plugins/Qt5/platforms,Resources/{StudioFonts,BuiltInPlugins}} \
    "$dst"/home/{tmp,Library/{Preferences,Logs,Caches,Application\ Support}}
export TMPDIR="$dst/home/tmp" CLANG_MODULE_CACHE_PATH="$dst/home/tmp/clang"
cp "$here/studio.sb" "$dst/"
engine="$out/MacOS/ReniumEngine"
if [[ -f "$here/view.dat" ]]; then
    python=("$here/python/bin/python3.13" -IBS)
else
    python=(python3)
    clang++ -O3 -std=c++17 -Wall -Werror "$here/layout.cpp" -o "$TMPDIR/layout"
fi

# Lay out the programs of this app. lacks: 0 nothing, 21 some parts, 20 the view itself.
lay() {
    src=$1/Contents
    lacks=0
    rm -rf "$out"/{Info.plist,Frameworks,MacOS}
    mkdir "$out/MacOS"
    cp -cR "$src"/{Info.plist,Frameworks} "$out/"
    # rbx puts a launcher for its helper in the place of Studio's program, and that beside it.
    program=$src/MacOS/RobloxStudio
    if grep -qF /RobloxStudio.bin "$program"; then program+=.bin; fi
    cp -c "$program" "$engine"
    cp -c "$src"/MacOS/{RobloxCrashHandler,*.dylib} "$out/MacOS/"
    cp "$here/studio" "$dst/"
    # Resolve Studio's arm64 code in the copy before changing any instructions.
    # A changed ABI keeps Studio's normal rendering and callbacks.
    if [[ -f "$here/view.dat" ]]; then
        "${python[@]}" "$here/layout.py" --package "$engine" "$here/layout" > "$dst/studio.dylib.layout" || lacks=$?
    else
        fits=$("${python[@]}" "$here/layout.py" --prepare "$engine" "$TMPDIR/layout") || lacks=$?
    fi
    case $lacks in
        0) "${python[@]}" "$here/pages.py" "$engine" "$dst/studio" || lacks=$? ;;
        21) "${python[@]}" "$here/pages.py" "$engine" "$dst/studio" || true ;;
        20) echo "Unrecognized Mac Studio layout. Keeping Studio's normal graphics path." >&2 ;;
        *) exit 1 ;;
    esac
}
version() {
    [[ -f $1/Contents/Info.plist ]] &&
        /usr/libexec/PlistBuddy -c "Print CFBundleShortVersionString" "$1/Contents/Info.plist"
}
# Whether this version may work here.
fine() {
    [[ -n $1 && " ${RENIUM_UNFIT:-} " != *" $1 "* ]] || return 1
    local after=${2:-${RENIUM_REFUSED:-${RENIUM_CHECK:-}}}
    [[ -z $after ]] || [[ ( $1 != "$after" || -n ${RENIUM_TRY:-} ) &&
        $(printf '%s\n' "$1" "$after" | sort -V | tail -1) == "$1" ]]
}
# Retry a silent connection without limiting how long a progressing download may take.
fetch() {
    curl -fsSL --retry 3 --connect-timeout 15 --speed-limit 1 --speed-time 30 "$@"
}

# Go on after each cut, for up to ten minutes without a connection. One that was never there fails soon.
# curl's own --retry would throw away what has come.
bring() {
    local url=$1 to=$2 heard=$SECONDS patience=60 refused=0 had code
    : > "$to"
    while had=$(wc -c < "$to"); do
        curl -fsSL -C - --connect-timeout 15 --speed-limit 1 --speed-time 30 -o "$to" "$url" && return
        code=$?
        if (($(wc -c < "$to") > had)); then heard=$SECONDS patience=600; fi
        case $code in
            22) ((++refused < 5)) || return 1 ;;
            23) return 1 ;; # The disk is full.
            33) ((++refused < 5)) || return 1
                : > "$to" ;; # This server or proxy cannot go on in the middle.
        esac
        ((SECONDS - heard < patience)) || return 1
        sleep 2
    done
}

# Rodium waits as long as it hears of progress. When it has ended, so does all of this.
tell() {
    trap '' PIPE
    while sleep 5 > /dev/null 2>&1; do
        echo "Loaded $(($(wc -c < "$1") / 1000000)) MB of about 600." || kill 0
    done
}

download() {
    local telling came=0
    echo "Loading Roblox Studio $2, about 600 MB."
    tell "$3" &
    telling=$!
    disown
    bring "https://setup.rbxcdn.com/mac/arm64/$1-RobloxStudioApp.zip" "$3" || came=$?
    kill $telling
    return "$came"
}

unpack() {
    ditto -xk "$1" "$2" &&
        codesign --verify --deep --strict -R='anchor apple generic and certificate leaf[subject.OU] = "2CFABCH843"' \
            "$2/RobloxStudio.app" && [[ $(version "$2/RobloxStudio.app") == "$3" ]]
}

load() {
    local at="$TMPDIR/loaded.noindex" saved= current
    if [[ -n ${RENIUM_TRY:-} ]]; then
        # A failed open can mean the person is signed out. A repair must still be
        # tried again, but need not fetch the same 600 MB for every trial. The
        # updater holds .copying and retires the current copy after a good open.
        current="$dst/../../now"
        [[ -d $current ]] || current=$here
        saved="$current/.studio-$1.zip"
        if [[ -f $saved ]]; then
            unpack "$saved" "$at" "$2" && return
            rm -rf "$at"
        fi
        rm -f "$current"/.studio-version-*.zip
    fi
    mkdir "$at" && download "$1" "$2" "$at/app.zip" &&
        unpack "$at/app.zip" "$at" "$2" || return 1
    if [[ -n $saved && -n ${RENIUM_REFUSED:-} ]]; then
        mv "$at/app.zip" "$saved" || true
    fi
    rm -f "$at/app.zip"
}

# The release checks also need the unmodified, verified app for the next build.
if [[ $named == --fetch ]]; then
    [[ $3 =~ ^version-[0-9a-f]{16}$ && $4 =~ ^[0-9]+(\.[0-9]+){3}$ ]] || exit 2
    load "$3" "$4"
    mv "$TMPDIR/loaded.noindex/RobloxStudio.app" "$dst/"
    exit
fi

latest() {
    # curl can discard a partial reply on retry only when it writes a file.
    fetch -o "$TMPDIR/latest.json" https://clientsettingscdn.roblox.com/v2/client-version/MacStudio &&
        "${python[@]}" -c 'import json, sys; v = json.load(sys.stdin); print(v["clientVersionUpload"], v["version"])' < "$TMPDIR/latest.json"
}

choose() {
    local app0=/Applications/RobloxStudio.app installed fallback= other before
    lacks=
    installed=$(version "$app0") || installed=
    if fine "$installed"; then
        # After a refusal, even a newer installed Studio can already be too old.
        # Prefer Roblox's latest if it has moved on again.
        if [[ -n ${RENIUM_REFUSED:-} ]]; then fallback=$installed; else lay "$app0"; fi
    fi
    if [[ $lacks != 0 ]]; then
        if [[ -n ${RENIUM_REFUSED:-}${RENIUM_CHECK:-} ]]; then
            other=$(latest) || other=
        else
            other=$(<"$here/studio.txt")
        fi
        [[ $other =~ ^version-[[:alnum:]]+[[:space:]][0-9]+(\.[0-9]+){3}$ ]] || other=
        if [[ -n ${RENIUM_CHECK:-} && -z $lacks ]] && ! fine "${other#* }"; then exit 10; fi
        # What the installed one lacks costs memory, but it works.
        if fine "${other#* }" "$fallback" && [[ ${other#* } != "$installed" ]] && load $other; then
            before=$lacks
            lay "$TMPDIR/loaded.noindex/RobloxStudio.app"
            if [[ $before == 21 && $lacks == 20 ]]; then lay "$app0"; fi
        elif [[ -n $fallback ]]; then
            lay "$app0"
        elif [[ -z $lacks ]]; then
            echo "Roblox has no other Studio that may work here, or it could not be loaded." >&2
            exit 1
        fi
    fi
}
if [[ -n $named ]]; then lay "$named"; else choose; fi
version "${src%/Contents}" > "$dst/version"
# Only replace a working engine in advance when the new copy is complete.
if [[ $lacks != 0 ]]; then
    [[ -z ${RENIUM_CHECK:-} ]] || exit 21
    why="Studio's normal graphics path is in use."
    if [[ $lacks == 21 ]]; then
        missing=$(awk '$1 == "missing" {print $2}' "$dst/studio.dylib.layout" 2>/dev/null | paste -sd, -)
        why="Some optimizations were left out${missing:+: $missing}."
    fi
    echo "Rodium has partial support for Studio $(cat "$dst/version"). $why" > "$dst/.renium-update"
fi
# Code signing requires data files in Resources. Studio looks beside its executable.
mkdir "$out/Resources/ClientSettings"
ln -s ../Resources/ClientSettings "$out/MacOS/ClientSettings"
# Studio opens no place beside twelve others, or when it thinks they fill
# the memory. As in renium-prep, an engine without windows needs neither rule.
# Include the test argument timeout too so rbx leaves the signed file intact.
# Studio downloads these window plugins again even if absent from the app.
# Give cached sign-in the same 25 seconds as Studio allows for renewal.
# Ask the driver where to sign in (mac_renewals.rs), then Roblox three times for
# 10 seconds, not twice for 5. Without an answer Studio shows an alert that
# nobody sees, and waits there for good.
# Take every mouse press. Studio drops one within 16 ms of the button's last.
# Use Studio's ordinary file writer for memory profiles. One startup thread
# can truncate the file another has mapped.
# Queue Studio's telemetry without holding Stop open for delivery. Game
# requests and BindToClose still get their normal deadlines.
# Skip the sampled API usage report for each closed DataModel, as on Windows.
# Studio asks for its Builder Sans without loading it. Qt then reads the names
# of every font on the Mac to find it.
# Start file transfers on HTTP/2. One stalled HTTP/3 connection can hold
# every other web request for a minute, as on Windows.
# A first picture can need thousands of files from one host. Give Studio
# the same room for parallel transfers as on Windows.
# Even with the files on disk, Studio waits for batches of asset lookups.
# Randomly enabling the MaterialVariant beta discards saved texture packs
# and changes Overlay. Leave the choice to the user's beta setting.
# Roblox's own checks of the lengths in a file, which it has not switched on yet. Without them a damaged
# animation rig crashes Studio, and a damaged attribute can ask for 50 GB, as on Windows.
# And its cure for a script that hears a StyleQuery switch and takes it out of its object. Without it
# Studio writes into the query's memory after that is freed, as there.
# And its cure for a union without normals, which crashes Studio when it is made ready to be drawn, and its
# end for the way up joints that move each other in a ring, which froze a test with an IKControl.
# The ground shows the plain material for up to 600 frames until the pack of a MaterialVariant is checked,
# which never comes in Edit once a test had it made. A picture draws only a few, as in fs.rs there.
# As in renium-prep, room for 64 players instead of 128, small tables that grow for doubled ids, and
# 64 KiB instead of 1 MiB for the short-lived data of each scheduler. But not its limit of 8 idle
# connections: a server's first answer in Solo then took 3.9 s instead of 0.2.
# Save every copy of a linked package in full, as there. Reopening one shared
# definition and the changes to each copy can duplicate parts.
# Keep a texture's upload buffer only while it uploads. Otherwise the light grids, text and
# changing images keep 21 MiB of them for as long as the renderer lives.
flags="$out/Resources/ClientSettings/ClientAppSettings.json"
cat > "$flags" <<'JSON'
{
    "FLogCloseDataModel": "6",
    "FFlagDebugSimulateUserAutoSaveStarted": "True",
    "FIntAutoSaveTimeoutIntervalMs": "301000",
    "FIntStudioLoginPageRolloutPercent4": 100,
    "FIntStudioMaxInstanceCount": "100000",
    "FIntStudioPerInstanceMemoryMB": "1",
    "FIntStudioStartPlayerSleepTimeMs": "0",
    "FIntServerAndClientsTestExecutorFetchTestArgTaskTimeoutInMs": "10000",
    "FIntStudioValidateCookieOnCachedLoginTimeoutMs": "25000",
    "FFlagStudioDiscoveryFetchUseConfigurableTimeout": "True",
    "FIntStudioDiscoveryFetchAttemptTimeoutMs": "10000",
    "FIntStudioDiscoveryFetchRetryLimit": "3",
    "FFlagReplicatorClearPprTasksOnRemoval": "True",
    "FFlagPerformanceControlEraseSecondaryMetricsOnUnregister": "True",
    "FFlagStudioLoadInBuilderSans": "True",
    "FFlagGenerationServiceEnableGenerateAnimation": "True",
    "FFlagStudioUseFastCollisionDetector": "True",
    "FFlagExtractPackageDefinition_Dehydration": "False",
    "FFlagGraphicsMetalTransientDynamicStaging": "True",
    "DFFlagAnimationRigValidateBinaryData": "True",
    "DFFlagCLI214416Fix": "True",
    "DFFlagCLI240840": "True",
    "DFFlagCLI241302Fix": "True",
    "DFFlagIkControlFixHierarchyTraversal": "True",
    "DFIntHttp3ConnectionRaceLostLimit": "0",
    "FIntHttpCurlMaxCachedHandlesPerHost": "32",
    "DFIntNumConcurrentBatchWorkflowsPerAssetProviderInstance": "4",
    "FIntMaterialVariantAlphaModeRolloutHundredthPercent": "0",
    "FIntMvTpValidationRetryLimit": "1",
    "DFIntHttpSendStatsEveryXSeconds": "5",
    "DFIntInfluxPointReporterShutdownTimeoutMs": "0",
    "DFIntAnalyticsMaxShutdownWaitTimeMs": "0",
    "DFIntAnalyticsMaxSendWaitTimeMs": "0",
    "DFIntEngineApiMetricsActiveThrottle": "0",
    "FIntCLI20390_2": "0",
    "FIntMmapForMemProfStorageThrottle": "0",
    "FIntMaxClients": "64",
    "FIntPooledControlBlocks": "0",
    "FIntSQLiteCacheSizePages": "16",
    "FIntStudioPreAllocateUniqueIdCollisionDetectorSize": "1000",
    "FIntTaskSchedulerMaxTempArenaSizeBytes": "65536",
    "FStringDisableOTAForPlugins": "Assistant,AssetManager,DraftsWidget,StartPage"
}
JSON
# As in renium-prep, extend the published policy only when available. Ask once
# during preparation, never at launch. An offline install still works.
if curl -qfs --compressed --max-time 3 -o "$TMPDIR/settings.json" https://clientsettingscdn.roblox.com/v2/settings/application/MacStudioApp; then
    "${python[@]}" - "$flags" "$TMPDIR/settings.json" <<'PY'
import json, sys
from pathlib import Path
flags, deployed = map(Path, sys.argv[1:])
key = "FStringHttpRetryOverridesDsv2Static"
target = "GET:apis.roblox.com:/studio-user-data-api/plugin-metadata"
try:
    policy = json.loads(deployed.read_bytes())["applicationSettings"][key]
except (KeyError, TypeError, ValueError):
    sys.exit()
if isinstance(policy, str) and target not in policy:
    settings = json.loads(flags.read_bytes())
    settings[key] = (policy + "|" if policy else "") + "503:" + target + ":linear:1:1"
    flags.write_text(json.dumps(settings))
PY
fi
rm -f "$TMPDIR/settings.json"
cp -cR "$src"/Plugins/Qt5/imageformats "$out/Plugins/Qt5/"
cp -c "$src"/Plugins/Qt5/platforms/libqoffscreen.dylib "$out/Plugins/Qt5/platforms/"
# Keep the game assets, scripts and shaders. As in renium-prep, Studio waits
# for CancellableDialog before it opens a place.
for item in "$src"/Resources/*; do
    case "${item##*/}" in
        BuiltInPlugins|BuiltInStandalonePlugins|StudioFonts) continue ;;
    esac
    cp -cR "$item" "$out/Resources/"
done
# Copy the files that this Studio still has into a folder.
take() {
    local folder=$1 file
    shift
    for file; do
        if [[ -e $file ]]; then cp -c "$file" "$folder/"; else echo "This Studio has no ${file##*/}." >&2; fi
    done
}
# Studio asks for all three families as it opens a place.
take "$out/Resources/StudioFonts" \
    "$src"/Resources/StudioFonts/{BuilderSans-Regular.otf,FiraMono-Regular.ttf,SourceSansPro-{Regular,Bold,Semibold}.ttf}
# Studio's tools take the mouse back when a local plugin deactivates.
builtin=Resources/BuiltInPlugins/Optimized_Embedded_Signature
standalone=Resources/BuiltInStandalonePlugins/Optimized_Embedded_Signature
mkdir -p "$out/$builtin" "$out/$standalone"
take "$out/$builtin" "$src/$builtin"/{*Dragger,PivotEditor,UIEditor,ViewSelector}.rbxm
take "$out/$standalone" "$src/$standalone"/{CancellableDialog,LoginPage,TransformDragger}.rbxm

# The omitted panels still contribute settings to the Edit model.
if [[ -x $host ]]; then
    reader=("$host")
else
    reader=(cargo run --quiet --release --manifest-path "$here/../../crates/renium-headless/Cargo.toml" --)
fi
"${reader[@]}" --plugin-flags "--skills=$dst/studio-skills.json" "$src/$builtin"/*.rbxm "$src/$standalone"/*.rbxm > "$out/Resources/ReniumPluginFlags.json"
if [[ $lacks != 20 ]]; then
    patch_text() {
        "${reader[@]}" --patch-text "$out/Resources/ExtraContent/models/DataModelPatch/DataModelPatch.rbxm" \
            "$out/$builtin"/*.rbxm "$out/$standalone"/*.rbxm
    }
    pack="$out/Resources/patch-text.pack"
    # Repeated builds can clone the last pack. Keep it only if this reader produces the same bytes.
    if [[ ! -f ${RENIUM_PATCH_TEXT:-} ]] || ! cp -c "$RENIUM_PATCH_TEXT" "$pack" ||
            ! (set -o pipefail; patch_text | cmp -s "$pack" -) 2>/dev/null; then
        rm -f "$pack"
        patch_text > "$pack" || rm -f "$pack"
    fi
    tree="$out/Resources/patch-tree.pack"
    "${reader[@]}" --patch-tree "$out/Resources/ExtraContent/models/DataModelPatch/DataModelPatch.rbxm" "$pack" \
        "$out/$builtin"/*.rbxm > "$tree" || rm -f "$tree"
    pack="$out/Resources/studio-text.pack"
    "${python[@]}" "$here/texts.py" "$engine" > "$pack" || rm "$pack"
fi

# From macOS 13 on, pages of pointers nobody changes stay clean in this form.
# The crash handler needs Roblox's signature on the allocator it loads.
if [[ $(sw_vers -productVersion | cut -d. -f1) -ge 13 ]]; then
    for file in "$engine" "$out"/Frameworks/*.framework/Versions/5/Qt* "$out"/MacOS/lib*.dylib "$out"/Plugins/Qt5/*/*.dylib; do
        [[ $file != */libmimalloc.* ]] || continue
        "${python[@]}" "$here/fixups.py" "$file" || echo "Keeping the pointer tables of ${file##*/}." >&2
    done
fi

# rbx recognizes functions by their bytes. It puts Roblox's instructions back in its own copy with this list.
"${python[@]}" "$here/layout.py" --words "$program" "$engine" "$out/Resources/ReniumEngine.words"
ln -s ../Resources/ReniumEngine.words "$out/MacOS/ReniumEngine.words"

plist="$out/Info.plist"
plutil -replace CFBundleIdentifier -string studio.renium.headless "$plist"
plutil -replace CFBundleExecutable -string ReniumEngine "$plist"
plutil -replace CFBundleName -string ReniumEngine "$plist"
plutil -insert LSBackgroundOnly -bool YES "$plist"
for key in CFBundleDocumentTypes CFBundleURLTypes UTExportedTypeDeclarations; do
    plutil -remove "$key" "$plist"
done
codesign --force --sign - "$app"
if [[ -f "$here/view.dat" ]]; then
    adapter=studio
    if [[ $lacks == 20 ]]; then adapter=fallback; fi
    cp "$here/$adapter.dylib" "$dst/studio.dylib"
    cp "$here/browser.dylib" "$dst/"
else
    rm "$TMPDIR/layout"
    view=()
    if [[ $lacks != 20 ]]; then view+=(-DRENIUM_LAZY_VIEW); fi
    while IFS= read -r define; do view+=("$define"); done <<< "$fits"
    bash "$here/compile.sh" "$dst" "$out/Frameworks" "${view[@]}"
fi
chmod +x "$dst/studio"
# macOS looks through a program of this size for seven seconds before its first start. That belongs here, not into the first open.
RENIUM_ONLY_CHECKED=1 DYLD_INSERT_LIBRARIES="$dst/studio.dylib" "$engine" > /dev/null 2>&1 || echo "Studio's first start failed." >&2
rm -rf "$TMPDIR/loaded.noindex"
if [[ -n ${RENIUM_UNFIT+set} ]]; then
    # A copy beside the first one, which has the sign-in.
    rm -rf "$dst/home"
fi
if [[ -x $host ]]; then
    # What makes the next copy, when Roblox no longer accepts this one.
    mkdir "$dst/kit"
    for file in "$here"/*; do [[ ! -f $file || $file -ef $host ]] || cp "$file" "$dst/kit/"; done
    for dir in python SignIn.app; do
        if [[ -d "$here/$dir" ]]; then cp -R "$here/$dir" "$dst/kit/"; fi
    done
    # Builds and updaters replace the original host. Both names follow it.
    cp "$host" "$dst/kit/renium-headless"
    ln -s renium-headless "$dst/kit/rodium"
    ln "$dst/kit/renium-headless" "$dst/renium-headless"
    ln -s renium-headless "$dst/rodium"
    # The program that started this says itself where it is in the end.
    [[ -n ${RENIUM_REFUSED+set} ]] || echo "Installed $dst/rodium"
fi
