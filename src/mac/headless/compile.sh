#!/bin/bash
# Link our adapters against Studio's Qt at build time.
set -eu
here=$(cd "$(dirname "$0")" && pwd -P)
dst=$1 frameworks=$2
shift 2
studio() {
    local name=$1
    shift
    clang -Os -Wall -Werror -dynamiclib "$here/studio.m" "$here/signin.m" "$here/control.mm" "$here/screen.mm" "$here/sound.mm" "$here/view.mm" "$@" -o "$dst/$name.dylib" \
        -install_name "@rpath/$name.dylib" -F"$frameworks" -framework QtWidgets -framework QtGui -framework QtCore -framework AppKit \
        -framework QuartzCore -framework ImageIO -framework CoreGraphics -framework AudioToolbox -framework CoreAudio \
        -framework GameController -lc++ -lz
}
if [[ $1 == --package ]]; then
    clang++ -O3 -std=c++17 -Wall -Werror "$here/layout.cpp" -o "$dst/layout"
    studio studio -DRENIUM_PACKAGED -DRENIUM_LAZY_VIEW
    studio fallback -DRENIUM_PACKAGED
else
    studio studio "$@"
fi
clang++ -std=c++17 -Os -Wall -Werror -dynamiclib "$here/browser.mm" -o "$dst/browser.dylib" \
    -install_name @rpath/browser.dylib -F"$frameworks" -framework QtWidgets -framework QtGui -framework QtCore -framework Foundation
