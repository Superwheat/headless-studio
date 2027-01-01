#!/bin/bash
# Builds renium-engine-linux-x86_64.tar.gz, one folder with the engine without a window: Wine, DXVK, our replaced libraries, a starter and the Windows programs. See docs/linux.md.
#   sudo linux/build.sh --app DIR [--work DIR] [--jobs N] [STAGE...]
# DIR of --app holds renium-headless.exe and renium_backend.dll, for a release also build.txt with its number and libraries.txt (release/libraries.py). Stages: fetch root tools wine dxvk driver own setup package (default: all).
# Runs on any x86-64 Linux as root (it uses chroot, nothing else); the compilers run as an ordinary user inside. What it takes is in pins.env.
set -eo pipefail; unset CDPATH
H=$(cd "$(dirname "$0")" && pwd); WORK=/var/tmp/headless-linux APP= JOBS=$(nproc); S=()
while [ $# -gt 0 ]; do case $1 in --app) APP=$(realpath "$2"); shift 2;; --work) WORK=$2; shift 2;; --jobs) JOBS=$2; shift 2;; -*) sed -n 2,5p "$0"; exit 2;; *) S+=("$1"); shift;; esac; done
[ ${#S[@]} -gt 0 ] || S=(fetch root tools wine dxvk driver own setup package)
# Keep the paths used to unpack and remove build trees relative to this directory.
mkdir -p -- "$WORK"; cd -P -- "$WORK"
[[ $PWD != / ]] || { echo "Use a separate --work directory"; exit 2; }
WORK=. R=./root; mkdir -p dl log; . "$H/pins.env"
say() { echo "$(date +%H:%M:%S) $*"; }
# in the build root, as an ordinary user, in /b. The library path: without /proc, which a chroot lacks, programs do not find their own folder.
in_root() { chroot --userspec=1000:1000 $R /usr/bin/env -i HOME=/b PATH=/b/rust/bin:/usr/bin:/bin LD_LIBRARY_PATH=/b/rust/lib LC_ALL=C.UTF-8 JOBS=$JOBS nice -n 10 bash -eo pipefail -c "cd /b; $1"; }
into() { mkdir -p $R/b/$1; cp -r "${@:2}" $R/b/$1/; chown -R 1000:1000 $R/b/$1; }

fetch() { while read -r name sum url; do [ -n "$name" ] || continue; f=$WORK/dl/$name
  echo "$sum  $f" | sha256sum -c --quiet 2>/dev/null && continue; echo "fetching $name"; curl -fsSL --retry 3 -o $f.new "$url"; echo "$sum  $f.new" | sha256sum -c --quiet || { echo "$name is not the file pins.env names"; exit 1; }; mv $f.new $f; done <<< "$PINS"; }

# A build root: folder, archive, Ubuntu's name for it, the list of packages
mkroot() { local R=$1; cmp -s "$4" $R/ready && return; export DEBIAN_FRONTEND=noninteractive LC_ALL=C
  [ -e $R/etc/apt/apt.conf.d/99own ] || { rm -rf $R; mkdir -p $R; tar xzf $WORK/dl/$2 -C $R; mkdir -p $R/etc/ssl/certs; cp /etc/resolv.conf $R/etc/; cp /etc/ssl/certs/ca-certificates.crt $R/etc/ssl/certs/
    while read -r n i; do [ -e $R/dev/$n ] || mknod -m 666 $R/dev/$n c 1 $i; done <<< $'null 3\nzero 5\nrandom 8\nurandom 9'
    rm -f $R/etc/apt/sources.list.d/*; for s in $3 $3-updates $3-security; do echo "deb https://snapshot.ubuntu.com/ubuntu/$SNAPSHOT $s main universe"; done > $R/etc/apt/sources.list
    printf '#!/bin/sh\nexit 101\n' > $R/usr/sbin/policy-rc.d; chmod +x $R/usr/sbin/policy-rc.d; printf 'APT::Install-Recommends "0";\nAcquire::Check-Valid-Until "0";\nAcquire::Retries "3";\n' > $R/etc/apt/apt.conf.d/99own; }
  chroot $R apt-get update -q; chroot $R apt-get install -y -q $(cat "$4"); chroot $R apt-get clean
  chroot $R id -u build 2>/dev/null || chroot $R useradd -u 1000 -d /b -m build; cp "$4" $R/ready; }
root() { mkroot $R ubuntu-base.tar.gz noble "$H/packages.txt"; }

tools() { [ -d $R/b/rust ] || {
  for t in rust rust-musl; do mkdir -p $WORK/$t; tar xf $WORK/dl/$t.tar.xz -C $WORK/$t --strip-components=1; $WORK/$t/install.sh --prefix="$PWD/$R/b/rust.new" --components=$([ $t = rust ] && echo rustc,cargo,rust-std-x86_64-unknown-linux-gnu || echo rust-std-x86_64-unknown-linux-musl) --disable-ldconfig; rm -rf $WORK/$t; done; mv $R/b/rust.new $R/b/rust; }; }

# Our own Wine: only the parts the engine and Renium's window use, on an older system, so that it runs from glibc 2.31 on
wine() { local R=$WORK/wine-root; mkroot $R wine-base.tar.gz focal "$H/wine/packages.txt"; cp $WORK/dl/ntsync.h $R/usr/include/linux/
  rm -rf $R/b/parts; into parts "$H"/wine/parts.{txt,py} "$H"/patches/wine/*.patch; rm -rf $R/b/{wine,wine-build,freetype,out}; for t in llvm wine freetype; do [ -d $R/b/$t ] || { mkdir $R/b/$t; tar xf $WORK/dl/$t.tar.xz -C $R/b/$t --strip-components=1 --no-same-owner; chown -R 1000:1000 $R/b/$t; }; done
  into wine/programs/reniumhost "$H"/wine/host.c
  in_root 'export PATH=/b/llvm/bin:/usr/bin:/bin LD_LIBRARY_PATH=/b/llvm/lib
    (cd freetype; ./configure -q --prefix=/usr --disable-static --with-{zlib,bzip2,png,harfbuzz,brotli}=no; make -s -j$JOBS > /dev/null; make -s install DESTDIR=/b/out/freetype > /dev/null)
    cd wine; for p in ../parts/*.patch; do patch -s -p1 < $p; done; python3 ../parts/parts.py off . ../parts/parts.txt > ../parts/site
    # Of its translations those of the languages Renium speaks
    sed -i "/\.po/{/\t\(ar\|de\|en\|en_US\|es\|fr\|hi\|id\|it\|ja\|ko\|nl\|pl\|pt_BR\|pt_PT\|ru\|th\|tr\|vi\|zh_CN\|zh_TW\)\.po/!d}" po/Makefile.in; mkdir -p ../wine-build; cd ../wine-build
    export CONFIG_SITE=/b/parts/site PKG_CONFIG_PATH=/b/out/freetype/usr/lib/pkgconfig PKG_CONFIG_SYSROOT_DIR=
    ../wine/configure -q --prefix=/wine --enable-archs=x86_64 --with-mingw=clang --disable-tests --disable-win16 --without-{capi,cups,dbus,ffmpeg,gphoto,gssapi,gstreamer,hwloc,krb5,netapi,opencl,opengl,oss,pcap,pcsclite,sane,sdl,usb,v4l2,wayland} CFLAGS="-O2 -g0 -pipe" CROSSCFLAGS="-O2 -g0 -pipe" LDFLAGS="-Wl,--as-needed -Wl,-rpath,\\\$\$ORIGIN" > /dev/null'; wine_make; }
# Alone after a change in work/wine-root/b/wine. The build name tells the backend (window.rs) that this Wine gives no hidden window the keyboard.
wine_make() { local R=$WORK/wine-root
  into parts "$H"/wine/{engine.sh,maths.{sh,c,py}} $WORK/dl/win-libm.tar.gz
  in_root 'export PATH=/b/llvm/bin:/usr/bin:/bin LD_LIBRARY_PATH=/b/llvm/lib; cd wine-build; name="PACKAGE_VERSION=12.0-rc3 (Renium)"; make -s -j$JOBS "$name" > /dev/null; rm -rf ../out/{wine,full}; make -s -j$JOBS "$name" install-lib DESTDIR=/b/out > /dev/null; cd ../out; /usr/bin/strip --strip-unneeded wine/bin/wineserver wine/lib/wine/x86_64-unix/*.so freetype/usr/lib/libfreetype.so.6; mv wine full; mkdir -p wine/{bin,lib/wine,share/wine/fonts}
    mv full/bin/{wine,wineserver} wine/bin/; mv full/lib/wine/x86_64-{windows,unix} wine/lib/wine/; cp freetype/usr/lib/libfreetype.so.6 wine/lib/wine/x86_64-unix/; cp ../freetype/docs/FTL.TXT .; mv full/share/wine/{nls,wine.inf} wine/share/wine/; rm wine/share/wine/nls/icudtl.dat
    mv full/share/wine/fonts/{*.ttf,vgasys.fon,vgafix.fon,sserife.fon,coure.fon,smalle.fon} wine/share/wine/fonts/; find wine -name "*.a" -delete; llvm-strip wine/lib/wine/x86_64-windows/*; python3 ../parts/parts.py inf wine; rm -rf full; du -sh wine; objdump -T wine/bin/wineserver wine/lib/wine/x86_64-unix/*.so | grep -o "GLIBC_2[.0-9]*" | sort -V | tail -1
    mv wine/lib/wine/x86_64-windows/reniumhost.exe .
    cd ../wine-build; . ../parts/maths.sh; . ../parts/engine.sh'; }

pe_script() { into dcomp "$H/dcomp/pe.sed"; in_root 'x86_64-w64-mingw32-ld --verbose | sed -f dcomp/pe.sed > pe.ld'; }

# DXVK's own d3d11.dll and dxgi.dll but for our patches
dxvk() { pe_script; rm -rf $R/b/{patches,dxvk,dxvk-build}; into patches "$H"/patches/dxvk/*.patch  # with GCC: Clang's build crashes in D3D11CreateDevice
  in_root "git clone -q --depth 1 -b $DXVK_TAG --recursive --shallow-submodules https://github.com/doitsujin/dxvk dxvk; cd dxvk; git rev-parse HEAD | grep '^$DXVK_COMMIT'; git apply ../patches/*.patch
    meson setup --cross-file build-win64.txt --buildtype release ../dxvk-build > /dev/null; ninja -j\$JOBS -C ../dxvk-build src/{d3d11/d3d11,dxgi/dxgi}.dll | tail -3; mkdir -p ../out; for d in d3d11 dxgi; do x86_64-w64-mingw32-strip -o ../out/\$d.dll ../dxvk-build/src/\$d/\$d.dll; done"; }

# Mesa's driver that draws with the processor, with LLVM inside. Built here, but against the C library Wine is built with, so that it runs where Wine does.
driver() { rm -rf $R/b/{old,mesa,mesa-build,mesa-build-headless,meson,patches}; mkdir -p $R/b/old; cp -L $WORK/wine-root/usr/lib/x86_64-linux-gnu/{lib{c,m}.so.6,libpthread.so.0,libdl.so.2,librt.so.1,ld-linux-x86-64.so.2,libc_nonshared.a} $R/b/old/; into old "$H/driver/newer.c"; into patches "$H"/patches/mesa/*.patch; into dl $WORK/dl/{mesa.tar.xz,meson.tar.gz}
  rm -f $R/usr/lib/x86_64-linux-gnu/lib{z,zstd,drm,xshmfence,xcb-*}.so  # inside instead
  in_root 'for t in mesa meson; do mkdir $t; tar xf dl/$t.tar.?z -C $t --strip-components=1; done; for p in patches/*.patch; do patch -s -p1 -d mesa < $p; done
    cd old; gcc -O2 -fPIC -fno-builtin -c newer.c; ar rc newer.a newer.o; ln -s libm.so.6 libm.so; echo "GROUP ( $PWD/libc.so.6 $PWD/libc_nonshared.a $PWD/newer.a AS_NEEDED ( $PWD/ld-linux-x86-64.so.2 $PWD/libpthread.so.0 $PWD/libdl.so.2 $PWD/librt.so.1 ) )" > libc.so; cd ..
    a="['"'-L/b/old', '-static-libstdc++'"']"; printf "[binaries]\nllvm-config = '"'/usr/bin/llvm-config-20'"'\n[built-in options]\nc_link_args = $a\ncpp_link_args = $a\n" > native.txt
    mkdir -p out; d=src/gallium/targets/lavapipe/libvulkan_lvp.so
    build() { local dir=mesa-build$1 lib=out/lavapipe$1.so; shift
      python3 meson/meson.py setup $dir mesa "$@" --native-file native.txt --wrap-mode nodownload --buildtype release -Db_ndebug=true -D{vulkan-drivers=swrast,gallium-drivers=llvmpipe,llvm=enabled,shared-llvm=disabled,opengl=false,vulkan-layers=,video-codecs=} -D{glx,egl,gbm,gles1,gles2,zstd,lmsensors,valgrind,libunwind,expat,xmlconfig}=disabled -Dbuild-tests=false > setup.txt || { tail -20 setup.txt; exit 1; }
      ninja -j$JOBS -C $dir $d | tail -3; strip -o $lib $dir/$d; }
    # Keep VK_EXT_headless_surface and swapchains even without a window system.
    build -headless -Dplatforms= -Dc_args=-DLVP_USE_WSI_PLATFORM
    # Resolve every symbol now, as on a server with LD_BIND_NOW and no X libraries.
    python3 -c "import ctypes, sys; ctypes.CDLL(sys.argv[1])" out/lavapipe-headless.so
    for d in llvm-20-dev libzstd-dev zlib1g-dev libdrm-dev libxshmfence-dev libxcb1-dev libstdc++-13-dev; do echo "==== $d"; cat /usr/share/doc/$d/copyright; done > out/driver-libraries.txt
    ls -la out/lavapipe*.so; objdump -p out/lavapipe*.so | grep NEEDED; objdump -T out/lavapipe*.so | grep -o "GLIBC_2[.0-9]*" | sort -Vu | tail -1'; }

own() { into dcomp "$H"/dcomp/{dcomp,letters,icuuc,encoders,entry}.cpp $WORK/dl/{vo-aacenc.tar.gz,codec_{api,app_def,def,ver}.h}; into fonts "$H/fonts/mkfont.py"; [ -d $R/b/harfbuzz ] || { mkdir $R/b/harfbuzz; tar xf $WORK/dl/harfbuzz.tar.xz -C $R/b/harfbuzz --strip-components=1 --no-same-owner; chown -R 1000:1000 $R/b/harfbuzz; }
  pe_script
  in_root 'mkdir -p out out/fonts; [ -e harfbuzz/harfbuzz.o ] || x86_64-w64-mingw32-g++-posix -O2 -fno-exceptions -fno-rtti -DHB_LEAN -DHB_NO_MT -c -o harfbuzz/harfbuzz.o harfbuzz/src/harfbuzz.cc
    x86_64-w64-mingw32-g++-posix -O2 -s -shared -static -Wl,-T,/b/pe.ld,-e,enter -Iharfbuzz/src -o out/dcomp.dll dcomp/{dcomp,letters,entry}.cpp harfbuzz/harfbuzz.o -ldwrite -ldxgi -ld3d11 -lgdi32 -luser32 -luuid -lole32
    [ -e aac/aac.o ] || { mkdir -p aac/o; tar xzf dcomp/vo-aacenc.tar.gz -C aac --strip-components=1; for f in aac/common/cmnMemory.c aac/aacenc/{basic_op,src}/*.c; do x86_64-w64-mingw32-gcc-posix -O2 -w -Iaac/common/include -Iaac/aacenc/{inc,basic_op} -c -o aac/o/$(basename $f .c).o $f; done; x86_64-w64-mingw32-ld -r -o aac/aac.o aac/o/*.o; }
    x86_64-w64-mingw32-g++-posix -O2 -s -shared -static -Wl,-T,/b/pe.ld,-e,enter -Iaac/common/include -Idcomp -o out/encoders.dll dcomp/{encoders,entry}.cpp aac/aac.o -lmfplat -lole32 -luuid
    x86_64-w64-mingw32-g++-posix -O2 -s -shared -nostdlib -e 0 -o out/icuuc.dll dcomp/icuuc.cpp; python3 fonts/mkfont.py out/fonts /usr/share/fonts
    '; }

# The starter and the standalone engine's preparer are static, so both can run on a bare system.
setup() { rm -rf $R/b/src; into src "$H"/../{Cargo.toml,Cargo.lock,studio.txt,crates,release}; into src/linux/launcher "$H"/launcher/{Cargo.toml,Cargo.lock,src}
  # Rust's own linker does not run without /proc
  printf '#!/bin/bash\nfor x; do shift; [ "$x" = -fuse-ld=lld ] || set -- "$@" "$x"; done; exec cc "$@"\n' > $R/b/hostcc; chmod 755 $R/b/hostcc
  in_root 'mkdir -p out; cd src/linux/launcher; 
    export CARGO_TARGET_DIR=/b/target CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/b/hostcc CC_x86_64_unknown_linux_musl=musl-gcc
    build() { local dest=$1 program=$2; shift 2; cargo build -q -j$JOBS --release --locked --target x86_64-unknown-linux-musl -p "$program" "$@"; cp $CARGO_TARGET_DIR/x86_64-unknown-linux-musl/release/$program ~/out/$dest; }
    build renium-setup renium-setup
    CARGO_PROFILE_RELEASE_STRIP=true CARGO_PROFILE_RELEASE_PANIC=abort build renium-prep renium-prep --manifest-path ../../Cargo.toml --no-default-features
    { python3 ../../release/libraries.py x86_64-unknown-linux-musl renium-setup; python3 ../../release/libraries.py x86_64-unknown-linux-musl --manifest-path ../../Cargo.toml --no-default-features renium-prep; } > ~/out/rust-libraries.txt'; }

package() { E=$R/b/renium-engine; rm -rf $E; mkdir -p $E/{app,lib,windows,licenses/wine}
  cp -r $WORK/wine-root/b/out/wine $E/wine; chown -R 0:0 $E/wine
  tar xzf $WORK/dl/dxvk.tar.gz -C $E/windows --strip-components=2 --wildcards '*/x64/*.dll'; cp $R/b/out/{d3d11,dxgi,dcomp,icuuc,encoders}.dll $E/windows/; cp "$H/windows.reg" $E/windows/renium.reg; cp -r $R/b/out/fonts $E/fonts
  cp "$APP"/{renium-headless.exe,renium_backend.dll} $E/app/; for f in build.txt libraries.txt; do [ ! -e "$APP/$f" ] || cp "$APP/$f" $E/app/; done; cp "$H/../crates/renium-headless/src/help.txt" $E/lib/; cp "$H/../../LICENSE" $E/; install -m 755 "$H/renium-headless.sh" $E/renium-headless; ln -s renium-headless $E/rodium
  cp $R/b/out/{renium-setup,renium-prep} $E/lib/; cp $R/b/out/lavapipe-headless.so $E/lib/lavapipe.so; echo '{"file_format_version": "1.0.0", "ICD": {"library_path": "./lavapipe.so", "api_version": "1.4.0"}}' > $E/lib/lavapipe.json
  cp -r "$H/vulkan" $E/lib/
  cp "$H"/licenses/* $R/usr/share/common-licenses/Apache-2.0 $R/b/out/{rust,driver}-libraries.txt $E/licenses/; cp $R/b/mesa/docs/license.rst $E/licenses/Mesa.txt; cp "$H"/patches/wine/*.patch "$H"/wine/{parts.txt,maths.{sh,c,py},host.c,engine.sh} $WORK/wine-root/b/out/FTL.TXT $E/licenses/wine/; chmod -R a+rX $E
  into parts "$H/wine/parts.py"
  # Two sums: of everything, and of what goes into the person's Wine folder (by what Wine is built from, because each build gives other bytes).
  sum() { find "$@" -type f ! -name package.txt -print0 | sort -z | xargs -0 sha256sum | sha256sum | cut -c1-16; }
  W=$(cd $E; { grep '^wine\|^llvm\|^win-libm\|^freetype' "$H/pins.env"; cat "$H"/wine/* "$H"/patches/wine/*; sum windows fonts; } | sha256sum | cut -c1-16)
  # No desktop, audio devices, Direct2D or its WineD3D and OpenGL dependencies.
  rm $E/windows/{d3d8,d3d9,d3d10core}.dll
  rm $E/wine/lib/wine/x86_64-unix/{winealsa,winepulse,winex11,wined3d,opengl32}.so
  local pe=$E/wine/lib/wine/x86_64-windows
  rm $pe/{aero.msstyles,explorer.exe,explorerframe.dll,winebrowser.exe,winex11.drv,regedit.exe,rundll32.exe,d2d1.dll,d3d10_1.dll,d3dcompiler_47.dll,wined3d.dll,opengl32.dll,dxva2.dll}
  rm $pe/{services,winedevice,rpcss}.exe
  cp $WORK/wine-root/b/out/reniumhost.exe $pe/wineboot.exe
  cp $WORK/wine-root/b/out/{shell32,evr}.dll $pe/
  chown 1000 $E/wine/share/wine/wine.inf; chmod -R a+rX $E
  in_root 'python3 parts/parts.py inf renium-engine/wine; python3 parts/parts.py check renium-engine/{wine,windows,app}'
  (cd $E; P=$(sum .); echo "$P $W-engine" > package.txt)
  O=$WORK/renium-engine-linux-x86_64.tar.gz; tar c -C $R/b --owner=0 --group=0 --sort=name renium-engine | gzip -9 > $O.new; mv $O.new $O; du -sh $E; ls -la $O; sha256sum $O; }

for s in "${S[@]}"; do
  case $s in
    package) [[ -d $APP ]] || { echo "package needs --app DIR"; exit 2; };;
    fetch|root|tools|wine|wine_make|dxvk|driver|own|setup) ;;
    *) echo "Unknown stage: $s"; exit 2;;
  esac
done
for s in "${S[@]}"; do t=$(date +%s); say "== $s"; set +e; ( set -e; "$s" ) > log/$s.txt 2>&1; e=$?; set -e; [ $e = 0 ] || { tail -30 log/$s.txt; say "$s failed, see $PWD/log/$s.txt"; exit 1; }; say "== $s done in $(( $(date +%s) - t )) s"; done
