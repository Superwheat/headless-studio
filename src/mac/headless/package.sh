#!/bin/bash
# Build on Apple silicon. The end user's Mac needs neither Xcode nor Python.
# BUILD=N is the number of a release. Without one the package never replaces itself.
set -eu
unset CDPATH
# Match Studio's arm64 deployment target, even on a newer build Mac.
export MACOSX_DEPLOYMENT_TARGET=11.0
here=$(cd "$(dirname "$0")" && pwd -P)
app=${1:-/Applications/RobloxStudio.app}
frameworks=$(cd "$app/Contents/Frameworks" && pwd -P)
cd "$here/../.."
# No folder of this Mac gets into the program.
printf -v CARGO_ENCODED_RUSTFLAGS '%s\037%s\037%s' "--remap-path-prefix=$HOME=home" \
    "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}/registry/src=crates" "--remap-path-prefix=$PWD=."
export CARGO_ENCODED_RUSTFLAGS
cargo build --release --locked -p renium-headless
release=$(cd "${CARGO_TARGET_DIR:-target}/release" && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/renium-headless.XXXXXX")
trap 'rm -rf "$work"' EXIT
kit="$work/rodium"
mkdir -p "$kit/python/bin" "$kit/python/lib/python3.13/lib-dynload"

# Only the standalone interpreter and the standard library used during preparation.
archive=${RENIUM_PYTHON_ARCHIVE:-$work/python.tar.gz}
if [[ -z ${RENIUM_PYTHON_ARCHIVE:-} ]]; then
    curl -fsSL --retry 3 -o "$archive" https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.13.18%2B20261215-aarch64-apple-darwin-install_only_stripped.tar.gz
fi
expected=d48c41b0e03bb060c3a87e18b00e4b1947671fb0286fa6c9066e1637f40c82c8
if [[ $(shasum -a 256 "$archive") != "$expected "* ]]; then
    echo "Unexpected Python archive checksum" >&2
    exit 1
fi
tar -xzf "$archive" -C "$work" python/bin/python3.13 python/lib/python3.13
p="$work/python/lib/python3.13"
cp "$work/python/bin/python3.13" "$kit/python/bin/"
cp -R "$p"/{LICENSE.txt,*.py,collections,encodings,importlib,json,pathlib,re} "$kit/python/lib/python3.13/"
cp "$p"/lib-dynload/{_blake2,_csv,_json,_posixsubprocess,_struct,fcntl,grp,math,select,zlib}.*.so "$kit/python/lib/python3.13/lib-dynload/"

cd "$here"
cp prepare.sh studio studio.sb layout.py layout.txt studio.txt pages.py fixups.py texts.py "$release/renium-headless" "$kit/"
ln -s renium-headless "$kit/rodium"
chmod +x "$kit"/{prepare.sh,studio}
cp ../../../LICENSE "$kit/"
(cd ../.. && python3 release/libraries.py aarch64-apple-darwin renium-headless) > "$kit/libraries.txt"
"$kit/python/bin/python3.13" -IBS layout.py --index "$kit/view.dat"
bash compile.sh "$kit" "$frameworks" --package
# Give the system browser session its own application identity, with no URL handlers.
login="$kit/SignIn.app/Contents"
mkdir -p "$login/MacOS"
cat > "$login/Info.plist" <<'PLIST'
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>SignIn</string>
    <key>CFBundleIdentifier</key><string>studio.renium.signin</string>
    <key>CFBundleName</key><string>Rodium</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>LSUIElement</key><true/>
</dict></plist>
PLIST
clang -Os -Wall -Werror login.m -framework AppKit -framework AuthenticationServices -o "$login/MacOS/SignIn"
codesign --force --sign - "$kit/SignIn.app"
uuidgen > "$kit/release"
[[ -z ${BUILD:-} ]] || echo "$BUILD" > "$kit/build.txt"
archive=renium-headless-mac-arm64.tar.gz
COPYFILE_DISABLE=1 tar -czf "$work/$archive" -C "$work" rodium
mv "$work/$archive" "$release/$archive"
