"""Use smaller allocation pages in the prepared arm64 copy of mimalloc."""
from hashlib import sha256
import os
from pathlib import Path
import struct
import subprocess
import sys


engine, launcher = map(Path, sys.argv[1:])
original = engine.with_name("libmimalloc.3.dylib")

def leave():
    print("Left out, as this Studio has another allocator: smaller pages", file=sys.stderr)
    sys.exit(21)


if os.sysconf("SC_PAGE_SIZE") != 16384:
    sys.exit()
if not original.is_file():
    leave()
data = bytearray(original.read_bytes())
# Every Studio signs the library anew, but its code stays the same for months.
code, at = b"", 32
for _ in range(struct.unpack_from("<I", data, 16)[0]):
    kind, size = struct.unpack_from("<II", data, at)
    if kind == 0x19 and data[at + 72:at + 88].rstrip(b"\0") == b"__text":  # LC_SEGMENT_64
        length, start = struct.unpack_from("<QI", data, at + 72 + 40)
        code = data[start:start + length]
    at += size
if sha256(code).hexdigest() != "ccbb7595fc742e0eb6e91ad597466af8139409b288dfed620b628e2921ecdd67":  # 0.751
    leave()

def rename(file, kind, before, after):
    """Replace a library name that fits in the existing load command."""
    count, size = struct.unpack_from("<II", file.read(32), 16)
    commands, at = file.read(size), 0
    for _ in range(count):
        cmd, length, start = struct.unpack_from("<III", commands, at)
        if cmd == kind and commands[at + start:at + length].rstrip(b"\0") == before:
            if len(after) >= length - start:
                leave()
            file.seek(32 + at + start)
            file.write(after.ljust(length - start, b"\0"))
            return
        at += length
    leave()

# Replication arenas need 16 KiB aligned to 16 KiB. Let power-of-two
# blocks up to that size use their natural alignment instead of taking
# double the space. The page header fits in the unused first slot.
struct.pack_into("<I", data, 0x23e4, 0xf140101f)  # cmp x0, #16384 (aligned allocation)
struct.pack_into("<II", data, 0x5f94,
                 0xf14012bf,  # cmp x21, #16384 (page layout)
                 0x1a9f87e9)  # cset w9, ls

# Studio asks for the same few sizes many thousand times, and four classes for each power of two round
# them up by a tenth. Fit the classes in between to these sizes: records of the undo history (200 bytes),
# place records (464), parts (648), the parts of the interface (1,056 to 3,472). Each size is
# still at most one class from its old one. The allocator fills its direct lookup from the same table.
BINS = {14: (192, 208), 19: (448, 464), 21: (640, 656), 23: (896, 960), 25: (1280, 1152), 27: (1792, 1776),
        29: (2560, 2816), 30: (3072, 2976), 31: (3584, 3472), 41: (20480, 18688)}
for table in (0x18588, 0x1c948):  # one for each heap template
    for number, (was, now) in BINS.items():
        if struct.unpack_from("<Q", data, table + 32 * number)[0] != was:
            leave()
        struct.pack_into("<Q", data, table + 32 * number, now)
# mi_bin above 64 bytes: the usual class, then one less or more if the table says so. This lies in the
# unused end of the last page of code.
WAY = 0x17fb0
if any(data[WAY:0x18000]):
    leave()
struct.pack_into("<3I", data, 0xed18,
                 0xf140093f,  # cmp x9, #8192 (size rounded up in words)
                 0x540001a8,  # b.hi 0xed50 (over 64 KiB)
                 0x14000000 | (WAY - 0xed20) // 4)
struct.pack_into("<19I", data, WAY,
                 0xd1000528,  # sub x8, x9, #1
                 0xdac0110a,  # clz x10, x8
                 0x9aca2108,  # lsl x8, x8, x10
                 0xd2801eb0,  # mov x16, #245 (4 * 63 - 3 - the leading 4)
                 0xcb0a0a10,  # sub x16, x16, x10, lsl #2
                 0x8b48f600,  # add x0, x16, x8, lsr #61
                 0xb0000008,  # adrp x8, 0x18000
                 0x91162108,  # add x8, x8, #0x588
                 0x8b001508,  # add x8, x8, x0, lsl #5
                 0xd37df129,  # lsl x9, x9, #3
                 0xf85e010a,  # ldur x10, [x8, #-32]
                 0xeb09015f,  # cmp x10, x9
                 0x9a9f37f0,  # cset x16, hs
                 0xf940010a,  # ldr x10, [x8]
                 0xeb09015f,  # cmp x10, x9
                 0x9a9f27f1,  # cset x17, lo
                 0xcb100000,  # sub x0, x0, x16
                 0x8b110000,  # add x0, x0, x17
                 0xd65f03c0)  # ret

# Budget 16 KiB per 64 KiB slice, less 192 bytes for the header and 16
# for rounding up the bitmap. Each slot also takes four bits. This fits
# nine 1,792-byte blocks per slice and nine Luau pages per eight slices.
# A block over 1 KiB can leave up to half of its 16 KiB unused: five of 2,816 bytes fit, and six almost. Give a slice the
# fewest 16 KiB pages of its four that leave at most 1/32, else 1/16 and so on. This lies in mi_reserve_huge_os_pages,
# which macOS does not support and nobody calls.
struct.pack_into("<21I", data, 0x5510,
                 0x52800180,  # mov w0, #12 (no memory)
                 0xd65f03c0,  # ret
                 0x8b140288,  # way: add x8, x20, x20 (range size in bytes to a quarter of it in bits)
                 0xf10006ff,  # cmp x23, #1 (slices)
                 0x540055c1,  # b.ne back
                 0xd37df2ab,  # lsl x11, x21, #3 (block)
                 0x9100116c,  # add x12, x11, #4
                 0x5280040f,  # mov w15, #32
                 0x52a00048,  # share: mov w8, #0x20000 (16 KiB)
                 0xd11a010d,  # size: sub x13, x8, #1664
                 0x9acc09ad,  # udiv x13, x13, x12 (slots)
                 0x9b0ba1ae,  # msub x14, x13, x11, x8 (what they leave)
                 0x9b0f7dce,  # mul x14, x14, x15
                 0xeb0801df,  # cmp x14, x8
                 0x54005489,  # b.ls back
                 0x91408108,  # add x8, x8, #0x20, lsl #12
                 0xeb140d1f,  # cmp x8, x20, lsl #3
                 0x54ffff09,  # b.ls size
                 0x53017def,  # lsr w15, w15, #1
                 0x35fffeaf,  # cbnz w15, share
                 0x1400029e)  # b back
struct.pack_into("<II", data, 0x5fd4,
                 0x17fffd51,  # b way
                 0xd11a0108)  # back: sub x8, x8, #1664

# Commit in 16 KiB steps on creation and extension, even for one slice.
# A committed arena bit can still refer to MADV_FREE_REUSABLE pages on macOS.
# Take the normal partial commit path so each range gets MADV_FREE_REUSE.
struct.pack_into("<I", data, 0x3a64, 0xf100069f)  # cmp x20, #1
struct.pack_into("<I", data, 0x5db8, 0x52800000)  # mov w0, #0
struct.pack_into("<I", data, 0x604c, 0x5287ffe8)  # mov w8, #0x3fff
struct.pack_into("<I", data, 0x6058, 0x9272c508)  # and x8, x8, #-0x4000
struct.pack_into("<I", data, 0xf970, 0x5287ffeb)  # mov w11, #0x3fff
struct.pack_into("<I", data, 0xf97c, 0x9272c537)  # and x23, x9, #-0x4000

# view.mm gives its heaps tags of their own. A thread that looks for a page takes its mark
# away, claims it and only then compares the tag. If it is another one and the page's last
# block has gone meanwhile, the thread frees the page and waits for that mark for good.
# Compare the tag first, as Studio's own category just before it. The mark keeps the page.
struct.pack_into("<7I", data, 0x6214,
                 0x39406a88,  # ldrb w8, [x20, #0x1a]
                 0x6b0802bf,  # cmp w21, w8
                 0x54000361,  # b.ne 0x6288 (put the mark back)
                 0x9100a289,  # add x9, x20, #0x28
                 0x52800028,  # mov w8, #1
                 0xf8e83129,  # ldsetal x8, x9, [x9]
                 0x37000349)  # tbnz w9, #0, 0x6294

# RobloxCrashHandler must still load Roblox's signed library. Link only the
# prepared engine to the private copy, before prepare.sh signs the app.
library = engine.with_name("librenium-mi.dylib")
library.write_bytes(data)
dependency = ("@rpath/" + original.name).encode()
name = ("@rpath/" + library.name).encode()
with library.open("r+b") as file:
    rename(file, 0xd, dependency, name)  # LC_ID_DYLIB
subprocess.run(["codesign", "--force", "--sign", "-", library], check=True)
with engine.open("r+b") as file:
    rename(file, 0xc, dependency, name)  # LC_LOAD_DYLIB
launcher.write_text(launcher.read_text().replace(
    "MIMALLOC_PAGE_COMMIT_ON_DEMAND=0", "MIMALLOC_PAGE_COMMIT_ON_DEMAND=1"))
