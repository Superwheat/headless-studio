#!/bin/bash
# run.sh PACKAGE [PROGRAM]   in an empty folder, as an ordinary user: the four pads as Linux's drivers describe them, no pad needed. Through the package's XInput, or with "sdl.exe 26" the way the engine asks
# before:  x86_64-w64-mingw32-gcc -O2 -o pads.exe pads.c;  gcc -O2 -shared -fPIC -o fake.so fake.c -ldl; for SDL as in sdl.c
export HOME=$PWD/home PADS=$PWD/dev WINEPREFIX=$PWD/prefix PATH=$1/wine/bin:$PATH LD_PRELOAD=$PWD/fake.so WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml,winemenubuilder.exe="; rm -rf dev end; mkdir -p home dev
[ -d prefix/drive_c/windows/system32 ] || { wineboot -u; wineserver -w; }
send() { head -c 24 /dev/zero >> dev/event$1; sleep .15; }   # one event: something has changed
plug() { cat > dev/event$1.txt; : > dev/event$1; }
xbox="$(printf 'key %x\n' 0x130 0x131 0x133 0x134 0x136 0x137 0x13a 0x13b 0x13c 0x13d 0x13e)"
{ sleep 1.5
echo "-- Xbox pad (xpad), then A, X, Y, left stick up-right, right trigger half, hat left"; plug 3 <<< "id 45e 28e 114
$xbox
abs 0 0 -32768 32767
abs 1 0 -32768 32767
abs 2 0 0 255
abs 3 0 -32768 32767
abs 4 0 -32768 32767
abs 5 0 0 255
abs 10 0 -1 1
abs 11 0 -1 1
ff"; sleep 1.6
for d in 130 133 134; do echo "down $d" >> dev/event3.txt; send 3; sed -i /down/d dev/event3.txt; done
sed -i 's/^abs 0 0/abs 0 32767/; s/^abs 1 0/abs 1 -32768/; s/^abs 5 0/abs 5 128/; s/^abs 10 0/abs 10 -1/' dev/event3.txt; send 3
echo "-- DualSense (hid-playstation), only readable; square, triangle, cross"; touch dev/event7.readonly; plug 7 <<< "id 54c ce6 8111
$(printf 'key %x\n' 0x130 0x131 0x133 0x134 0x136 0x137 0x138 0x139 0x13a 0x13b 0x13c 0x13d 0x13e)
abs 0 128 0 255
abs 1 128 0 255
abs 2 0 0 255
abs 3 128 0 255
abs 4 128 0 255
abs 5 0 0 255
abs 10 0 -1 1
abs 11 0 -1 1
ff"; sleep 1.6; for d in 134 133 130; do echo "down $d" >> dev/event7.txt; send 7; sed -i /down/d dev/event7.txt; done
echo "-- a mouse is no pad; an Android pad with its right stick on Z and RZ and pedals, opened by the system 2 s late"; plug 1 <<< "key 110"; touch dev/event9.locked; plug 9 <<< "id 2dc8 6101 111
$xbox
abs 0 128 0 255
abs 1 128 0 255
abs 2 255 0 255
abs 5 0 0 255
abs 9 255 0 255
abs a 0 0 255"; sleep 2; rm dev/event9.locked; sleep 1.5
echo "-- the Xbox pad's cable is pulled, then put in again"; touch dev/event3.gone; sleep .1; mv dev/event3 dev/was3; sleep .5; rm dev/event3.gone; mv dev/was3 dev/event3; sleep 1.6; touch end; } &
SDL_JOYSTICK_DIRECTINPUT=0 wine ${2:-pads.exe xinput1_4.dll}; wait
