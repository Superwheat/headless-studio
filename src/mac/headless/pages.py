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
# Match whole routines, so moving one, or changing an unrelated one, is harmless.
# Keep the registers, constants, local branches and calls' positions. Only BL and
# ADRP name addresses outside the routine that change when the library is linked.
limit, starts, at = 0, b"", 32
for _ in range(struct.unpack_from("<I", data, 16)[0]):
    kind, size = struct.unpack_from("<II", data, at)
    if kind == 0x19 and data[at + 8:at + 24].rstrip(b"\0") == b"__TEXT":
        limit = struct.unpack_from("<Q", data, at + 48)[0]
    if kind == 0x26:  # LC_FUNCTION_STARTS
        start, length = struct.unpack_from("<II", data, at + 8)
        starts = data[start:start + length]
    at += size


def signature(body):
    return sha256(body).hexdigest()[:20]


functions = {}
at = length = shift = 0
for byte in starts:
    length |= (byte & 127) << shift
    if byte >= 128:
        shift += 7
        continue
    if not length:
        break
    if at and at + length <= limit and not length % 4:
        body = data[at:at + length]
        for i, word in enumerate(memoryview(body).cast("I")):
            if word >> 26 == 0x25:
                struct.pack_into("<I", body, 4*i, 0x94000000)
            elif word & 0x9f000000 == 0x90000000:
                struct.pack_into("<I", body, 4*i, word & 0x9f00001f)
        key = signature(body)
        functions[key] = at if key not in functions else None
    at += length
    length = shift = 0


def locate(*variants):
    hits = [functions[key] + offset for key, offset in variants if functions.get(key)]
    if len(hits) != 1:
        leave()
    return hits[0]


# Instruction offsets within the two known forms, verified on 0.751 and 0.747–0.750.
aligned = locate(("9af9e8a4984419cead66", 0x40), ("a983a895f21967ed08fa", 0x40))
layout = locate(("39117f604bf3a3f732c5", 0x120), ("9aeed681f1318e5ad5cc", 0x114))
commit = locate(("39117f604bf3a3f732c5", 0x1d8), ("9aeed681f1318e5ad5cc", 0x194))
bin_of = locate(("5d209f3bbaf41127b6dc", 0x24))
reserve = locate(("605ae44cf9626d032d5f", 0), ("6f1194ea508fdec2c67e", 0))
arena = locate(("5ff12ae779b95614d43a", 0x10c), ("7e15e86c285ac4ac7273", 0x10c))
claim = locate(("ce22ccbfb79454abc5c5", 0x150))
extend = locate(("66551e59305109e5d5d8", 0x80), ("20a92c0ec68326ffdbba", 0x7c))
tag = locate(("bc09570d70dbbdca5934", 0x80), ("ee0b9f7e63def6fdc09b", 0x80))
# Only these calls return whole allocations to the bridge in studio.m.
mapping = locate(("18ce8c9f688050d7efc5", 0x50), ("5f17ff47712054190aef", 0x50))
decommit = locate(("73ac45239ece06a94549", 0x24))
# Also identify the callee of the one BL we replace.
whole = locate(("853f85abda11ae791482", 0), ("6794536eab9109e894e0", 0))
if struct.unpack_from("<I", data, claim)[0] != 0x94000000 | ((whole - claim) // 4 & 0x3ffffff):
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
struct.pack_into("<I", data, aligned, 0xf140101f)  # cmp x0, #16384 (aligned allocation)
struct.pack_into("<II", data, layout,
                 0xf14012bf,  # cmp x21, #16384 (page layout)
                 0x1a9f87e9)  # cset w9, ls

# Studio asks for the same few sizes many thousand times, and four classes for each power of two round
# them up by a tenth. Fit the classes in between to these sizes: records of the undo history (200 bytes),
# place records (464), parts (648), the parts of the interface (1,056 to 3,472). Each size is
# still at most one class from its old one. The allocator fills its direct lookup from the same table.
BINS = {14: (192, 208), 19: (448, 464), 21: (640, 656), 23: (896, 960), 25: (1280, 1152), 27: (1792, 1776),
        29: (2560, 2816), 30: (3072, 2976), 31: (3584, 3472), 41: (20480, 18688)}
# Locate both whole 74-row templates, the read-only one and the initial heap.
tables = [i for i in range(limit, len(data) - 74*32 + 1, 8)
          if data[i] == 8 and signature(data[i:i + 74*32]) == "8b41d2592c5a7870643a"]
if len(tables) != 2 or not 0 <= tables[0] - limit < 4096:
    leave()
for table in tables:
    for number, (was, now) in BINS.items():
        if struct.unpack_from("<Q", data, table + 32 * number)[0] != was:
            leave()
        struct.pack_into("<Q", data, table + 32 * number, now)
# mi_bin above 64 bytes: the usual class, then one less or more if the table says so. This lies in the
# unused end of the last page of code.
WAY = limit - 80
if limit % 4096 or not 0 < WAY - bin_of - 8 < 1 << 27 or any(data[WAY:limit]):
    leave()
struct.pack_into("<3I", data, bin_of,
                 0xf140093f,  # cmp x9, #8192 (size rounded up in words)
                 0x540001a8,  # b.hi to the large class (over 64 KiB)
                 0x14000000 | (WAY - bin_of - 8) // 4)
struct.pack_into("<19I", data, WAY,
                 0xd1000528,  # sub x8, x9, #1
                 0xdac0110a,  # clz x10, x8
                 0x9aca2108,  # lsl x8, x8, x10
                 0xd2801eb0,  # mov x16, #245 (4 * 63 - 3 - the leading 4)
                 0xcb0a0a10,  # sub x16, x16, x10, lsl #2
                 0x8b48f600,  # add x0, x16, x8, lsr #61
                 0xb0000008,  # adrp x8, next page
                 0x91000108 | (tables[0] - limit) << 10,  # add x8, x8, #table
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
way, back = reserve + 8, layout + 0x44
if not 80 < back - reserve < 1 << 20:
    leave()
struct.pack_into("<21I", data, reserve,
                 0x52800180,  # mov w0, #12 (no memory)
                 0xd65f03c0,  # ret
                 0x8b140288,  # way: add x8, x20, x20 (range size in bytes to a quarter of it in bits)
                 0xf10006ff,  # cmp x23, #1 (slices)
                 0x54000001 | (back - reserve - 16) << 3,  # b.ne back
                 0xd37df2ab,  # lsl x11, x21, #3 (block)
                 0x9100116c,  # add x12, x11, #4
                 0x5280040f,  # mov w15, #32
                 0x52a00048,  # share: mov w8, #0x20000 (16 KiB)
                 0xd11a010d,  # size: sub x13, x8, #1664
                 0x9acc09ad,  # udiv x13, x13, x12 (slots)
                 0x9b0ba1ae,  # msub x14, x13, x11, x8 (what they leave)
                 0x9b0f7dce,  # mul x14, x14, x15
                 0xeb0801df,  # cmp x14, x8
                 0x54000009 | (back - reserve - 56) << 3,  # b.ls back
                 0x91408108,  # add x8, x8, #0x20, lsl #12
                 0xeb140d1f,  # cmp x8, x20, lsl #3
                 0x54ffff09,  # b.ls size
                 0x53017def,  # lsr w15, w15, #1
                 0x35fffeaf,  # cbnz w15, share
                 0x14000000 | (back - reserve - 80) // 4)  # b back
struct.pack_into("<II", data, back - 4,
                 0x14000000 | ((way - back + 4) // 4 & 0x3ffffff),  # b way
                 0xd11a0108)  # back: sub x8, x8, #1664

# Commit in 16 KiB steps on creation and extension, even for one slice.
# A committed arena bit can still refer to MADV_FREE_REUSABLE pages on macOS.
# Take the normal partial commit path so each range gets MADV_FREE_REUSE.
struct.pack_into("<I", data, arena, 0xf100069f)  # cmp x20, #1
struct.pack_into("<I", data, claim, 0x52800000)  # mov w0, #0
struct.pack_into("<I", data, commit, 0x5287ffe8)  # mov w8, #0x3fff
struct.pack_into("<I", data, commit + 12, 0x9272c508)  # and x8, x8, #-0x4000
struct.pack_into("<I", data, extend, 0x5287ffeb)  # mov w11, #0x3fff
struct.pack_into("<I", data, extend + 12, 0x9272c537)  # and x23, x9, #-0x4000

# view.mm gives its heaps tags of their own. A thread that looks for a page takes its mark
# away, claims it and only then compares the tag. If it is another one and the page's last
# block has gone meanwhile, the thread frees the page and waits for that mark for good.
# Compare the tag first, as Studio's own category just before it. The mark keeps the page.
struct.pack_into("<7I", data, tag,
                 0x39406a88,  # ldrb w8, [x20, #0x1a]
                 0x6b0802bf,  # cmp w21, w8
                 0x54000361,  # b.ne to put the mark back
                 0x9100a289,  # add x9, x20, #0x28
                 0x52800028,  # mov w8, #1
                 0xf8e83129,  # ldsetal x8, x9, [x9]
                 0x37000349)  # tbnz w9, #0, already claimed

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
    "MIMALLOC_PAGE_COMMIT_ON_DEMAND=0", f"MIMALLOC_PAGE_COMMIT_ON_DEMAND=1 RENIUM_MI_CALLS={mapping:x},{mapping + 0x58:x},{decommit:x}"))
