Headless Studio for Linux is under the GNU Affero General Public License 3.0 (LICENSE). It contains these parts of others, each under its own licence:

Wine 12.0-rc3 (folder wine): GNU Lesser General Public License 2.1 or later, see LGPL-2.1.txt.
  Built from its source with few of its parts and with our changes; both are in the folder wine beside this file, the way of building is linux/build.sh in our source, https://github.com/Superwheat/headless-studio.
  Source: https://dl.winehq.org/wine/source/12.0/wine-12.0-rc3.tar.xz
win-libm (inside wine/lib/wine/x86_64-windows/ucrtbase.dll), changed by us: MIT licence, see win-libm.txt. Copyright 2002-2019 Advanced Micro Devices, Inc.
  Source: https://github.com/amd/win-libm (commit 6121d02aef0c775947d5dc655d7fc4ccfe2144ab). The changes are the files maths.* in the folder wine beside this file.
FreeType 2.14.3 (wine/lib/wine/x86_64-unix/libfreetype.so.6), unchanged: FreeType Project License, see wine/FTL.TXT. Portions of this software are copyright The FreeType Project (www.freetype.org). All rights reserved.
  You may replace the folder wine with a Wine of your own.
DXVK 3.2.1 (folder windows: dxgi, d3d11): zlib licence, see DXVK.txt.
  Source: https://github.com/doitsujin/dxvk (tag v3.2.1). Both are changed by us; the changes are linux/patches/dxvk in our source.
Mesa 26.3.3 (lib/lavapipe.so): MIT licence and similar ones, see Mesa.txt. Changed by us; the changes are linux/patches/mesa in our source.
  Source: https://archive.mesa3d.org/mesa-26.3.3.tar.xz. Inside it are LLVM 20 (Apache License 2.0 with LLVM's exceptions) and parts of libdrm, libxcb, libxshmfence, zlib, zstd and GCC's C++ library: their licences are in driver-libraries.txt.
HarfBuzz 15.2.0 (inside windows/dcomp.dll), unchanged: MIT licence, see HarfBuzz.txt.
  Source: https://github.com/harfbuzz/harfbuzz (tag 15.2.0).
vo-aacenc 0.1.3 (inside windows/encoders.dll), unchanged: Apache License 2.0, see Apache-2.0. Copyright 2003-2010 VisualOn.
  Source: https://github.com/mstorsjo/vo-aacenc (tag v0.1.3).
Noto Sans Symbols and Noto Sans Symbols 2 (fonts/symbols.ttf, fonts/symbols2.ttf): SIL Open Font License 1.1, see OFL.txt.
  symbols.ttf has one sign added by us (the return arrow).
Noto Sans CJK KR (fonts/hangul.ttf): the same licence. Only its Korean letters, by us, under the name Renium Hangul.
Droid Sans Fallback (fonts/cjk.ttf), unchanged: Apache License 2.0, see Apache-2.0. Copyright 2006-2010 Google Corp.
  Source: https://android.googlesource.com/platform/frameworks/base/, from Ubuntu's package fonts-droid-fallback.
Rust libraries (inside lib/renium-setup and lib/renium-prep): their licences are in rust-libraries.txt, those of the libraries inside app in app/libraries.txt.

Roblox Studio is not part of this package. The first start fetches it from Roblox, under Roblox's terms.
