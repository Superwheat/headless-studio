# Sourced in Wine's build directory. The last digits of sin, atan2 or log are those of the C library, and Windows' has
# them from AMD's win-libm. The same code goes into ucrtbase.dll here. pow, exp2, log2, cbrt, erf and expm1 stay Wine's.
rm -rf maths; mkdir maths; tar xzf ../parts/win-libm.tar.gz -C maths --strip-components=1; cp ../parts/maths.c maths/
(cd maths; rm pow.asm fmod.asm fmodf.asm tan.c tanf.c; python3 ../../parts/maths.py *.asm
# The names nobody reads here. The headers come first, because libm_util.h gives "long" 64 bits.
(echo '#pragma once'; printf '#include <%s>\n' emmintrin.h errno.h float.h math.h stdio.h; echo 'enum {'; grep -oh '\bOP_[A-Z0-9]*\|_FpCode[A-Z][A-Za-z0-9]*' *.c | sort -u | sed 's/$/,/'; echo '};') > fpieee.h
for f in *.asm; do llvm-ml -m64 -c -Fo${f%.asm}.o $f; done
cc() { x86_64-w64-mingw32-clang -c -O2 -fms-extensions -fno-builtin -w -I. -include fpieee.h "$@"; }
for f in maths {exp,log,sincos}_special remainder_piby2 remainder_piby2f; do cc -o $f.o $f.c; done
for f in {acos,asin,atan,atan2,cosh,sinh,tanh}{,f}; do
  # Microsoft's compiler joins more in some files than in others
  case $f in acos*|asin*) c=fast;; *) c=on;; esac
  cc -D$f=${f}_sse -ffp-contract=off -o ${f}_sse.o $f.c; cc -D$f=${f}_fma -mfma -ffp-contract=$c -o ${f}_fma.o $f.c
done)
# Wine's cexp brings its exp along; the first one counts.
sed -E '
  s#dlls/ucrtbase/x86_64-windows/ucrtbase\.dll#maths/ucrtbase.dll#g
  s#^(  dlls/ucrtbase/version\.res )(libs/musl/x86_64-windows/libmusl\.a dlls/ntdll)#\1-Wl,-force:multiple maths/*.o \2#
' Makefile | make -sf - "$name" maths/ucrtbase.dll
llvm-strip -o ../out/wine/lib/wine/x86_64-windows/ucrtbase.dll maths/ucrtbase.dll
