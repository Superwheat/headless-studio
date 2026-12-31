# Sourced in Wine's build directory. Keep the desktop libraries for the AppImage.
mkdir -p engine

# Studio uses shell32 for paths and folders. Leave out desktop icons and file-copy animations.
sed -E '/ (ICON|BITMAP|AVI) resources\//d' ../wine/dlls/shell32/shell32.rc > engine/shell32.rc

# Studio imports MFCreateVideoSampleFromSurface. The video presenter would pull in all
# of Direct3D 9. Build Wine's sample implementation with the GUIDs normally in evr.c.
grep ' MFCreateVideoSample' ../wine/dlls/evr/evr.spec > engine/evr.spec
sed '/^#include "dxva2api.h"/i #include "initguid.h"' ../wine/dlls/evr/sample.c > engine/sample.c

sed -E '
  s#\.\./wine/dlls/(shell32|evr)/(shell32\.rc|evr\.spec|sample\.c)#engine/\2#g
  s#dlls/shell32/shell32\.res#engine/shell32.res#g
  s#dlls/(shell32|evr)/x86_64-windows/(shell32\.dll|evr\.dll|sample\.o)#engine/\2#g
  s#dlls/evr/x86_64-windows/((evr|main|mixer|presenter)\.o|evr_classes_r\.res)##g
' Makefile | make -sf - "$name" engine/{shell32,evr}.dll
for f in shell32 evr; do llvm-strip -o ../out/$f.dll engine/$f.dll; done
