"""Let macOS fill in a program's pointers page by page as they are read.

Studio's program still lists them the old way, so every start writes nine MiB
of tables that never change again. In the chained form, macOS 13 and later keep
those pages clean and shared. The pointers and what they lead to stay the same.
"""
import struct
import subprocess
import sys


def chain(data):
    count, size = struct.unpack_from("<II", data, 16)
    at, commands, segments, info = 32, [], [], None
    for _ in range(count):
        kind, length = struct.unpack_from("<II", data, at)
        if kind == 0x19:  # LC_SEGMENT_64
            segments.append(struct.unpack_from("<QQQQ", data, at + 24))
        elif kind == 0x80000022:  # LC_DYLD_INFO_ONLY
            info = len(commands), struct.unpack_from("<10I", data, at + 8)
        commands.append(bytes(data[at:at + length]))
        at += length
    if not info:
        return False
    place, (rebase, rebases, bind, binds, weak, weaks, lazy, lazies, exports, exported) = info
    base = next(vm for vm, _, offset, stored in segments if offset == 0 and stored)

    # What goes where. A bind replaces the rebase of the same pointer, and a
    # weak one asks every library for the definition all of them share.
    fixes = {}
    for where in read_rebases(data[rebase:rebase + rebases], segments):
        target, = struct.unpack_from("<Q", data, file_offset(where, segments))
        low = (target & (1 << 56) - 1) - base
        assert 0 <= low < 1 << 36, hex(where)
        fixes[where] = low | target >> 56 << 36
    imports, addends = {}, set()
    for start, length, shared in (bind, binds, False), (lazy, lazies, False), (weak, weaks, True):
        for where, name, library, optional, addend in read_binds(data[start:start + length], segments):
            key = name, -3 if shared else library, optional
            fixes[where] = imports.setdefault(key, len(imports)), addend
            addends.add(addend)
    assert all(0 <= a < 256 for a in addends) and all(-4 < library < 240 for _, library, _ in imports)

    names, table = bytearray(b"\0"), bytearray()
    for name, library, optional in imports:
        table += struct.pack("<I", library & 255 | optional << 8 | len(names) << 9)
        names += name + b"\0"
    starts, where = [], sorted(fixes)
    assert all(w % 4 == 0 for w in where)
    infos = bytearray()
    first = 4 + 4 * len(segments)
    for vm, _, _, stored in segments:
        inside = [w for w in where if vm <= w < vm + stored]
        if not inside:
            starts.append(0)
            continue
        infos += bytes(-(first + len(infos)) % 8)
        starts.append(first + len(infos))
        pages = [0xffff] * ((inside[-1] - vm) // 0x4000 + 1)
        for w, later in zip(inside, inside[1:] + [None]):
            page = (w - vm) // 0x4000
            if pages[page] == 0xffff:
                pages[page] = (w - vm) % 0x4000
            step = (later - w) // 4 if later and (later - vm) // 0x4000 == page else 0
            fix = fixes[w]
            value = 1 << 63 | fix[1] << 24 | fix[0] if isinstance(fix, tuple) else fix
            struct.pack_into("<Q", data, file_offset(w, segments), value | step << 51)
        infos += struct.pack("<IHHQIH", 22 + 2 * len(pages), 0x4000, 6, vm - base, 0, len(pages))
        infos += struct.pack(f"<{len(pages)}H", *pages)
    chains = struct.pack(f"<I{len(starts)}I", len(starts), *starts) + infos
    chains += bytes(-len(chains) % 4)
    header = struct.pack("<7I", 0, 32, 32 + len(chains), 32 + len(chains) + len(table), len(imports), 1, 0) + bytes(4)
    blob = header + chains + table + names
    blob += bytes(-len(blob) % 8)
    old = [(a, n) for a, n in ((rebase, rebases), (bind, binds), (weak, weaks), (lazy, lazies)) if n]
    assert all(a + n == b for (a, n), (b, _) in zip(old, old[1:]))
    room, space = old[0][0], sum(n for _, n in old)
    assert len(blob) <= space
    data[room:room + space] = blob.ljust(space, b"\0")
    commands[place] = struct.pack("<8I", 0x80000034, 16, room, len(blob), 0x80000033, 16, exports, exported)
    data[32:32 + size] = b"".join(commands) + bytes(16)
    struct.pack_into("<II", data, 16, count + 1, size - 16)
    return True


def file_offset(where, segments):
    for vm, _, offset, stored in segments:
        if vm <= where <= vm + stored - 8:
            return where - vm + offset
    raise AssertionError(hex(where))


def number(code, at, signed=False):
    value = shift = 0
    while True:
        byte = code[at]
        at += 1
        value |= (byte & 127) << shift
        shift += 7
        if byte < 128:
            return (value - (1 << shift) if signed and byte & 64 else value), at


def read_rebases(code, segments):
    at = where = 0
    while at < len(code):
        op, low = code[at] & 0xf0, code[at] & 15
        at += 1
        times, skip = 0, 0
        if op == 0x00:
            return
        elif op == 0x10:
            assert low == 1
        elif op == 0x20:
            add, at = number(code, at)
            where = segments[low][0] + add
        elif op == 0x30:
            add, at = number(code, at)
            where = where + add & (1 << 64) - 1
        elif op == 0x40:
            where += low * 8
        elif op == 0x50:
            times = low
        elif op == 0x60:
            times, at = number(code, at)
        elif op == 0x70:
            times = 1
            skip, at = number(code, at)
        elif op == 0x80:
            times, at = number(code, at)
            skip, at = number(code, at)
        else:
            raise AssertionError(hex(op))
        for _ in range(times):
            yield where
            where = where + 8 + skip & (1 << 64) - 1


def read_binds(code, segments):
    at = where = library = addend = 0
    name, optional = b"", False
    while at < len(code):
        op, low = code[at] & 0xf0, code[at] & 15
        at += 1
        times, skip = 0, 0
        if op == 0x00:
            continue  # the end of one lazy bind, or padding
        elif op == 0x10:
            library = low
        elif op == 0x20:
            library, at = number(code, at)
        elif op == 0x30:
            library = low - 16 if low else 0
        elif op == 0x40:
            end = code.index(0, at)
            name, optional, at = bytes(code[at:end]), bool(low & 1), end + 1
        elif op == 0x50:
            assert low == 1
        elif op == 0x60:
            addend, at = number(code, at, True)
        elif op == 0x70:
            add, at = number(code, at)
            where = segments[low][0] + add
        elif op == 0x80:
            add, at = number(code, at)
            where = where + add & (1 << 64) - 1
        elif op == 0x90:
            times = 1
        elif op == 0xa0:
            times = 1
            skip, at = number(code, at)
        elif op == 0xb0:
            times, skip = 1, low * 8
        elif op == 0xc0:
            times, at = number(code, at)
            skip, at = number(code, at)
        else:
            raise AssertionError(hex(op))
        for _ in range(times):
            yield where, name, library, optional, addend
            where = where + 8 + skip & (1 << 64) - 1


if __name__ == "__main__":
    with open(sys.argv[1], "r+b") as file:
        before = file.read()
        contents = bytearray(before)
        if contents[:4] != b"\xcf\xfa\xed\xfe" or not chain(contents):
            sys.exit()
        # The copy shares the disk with the installed Studio, except for what is written to it.
        for at in range(0, len(contents), 16384):
            if contents[at:at + 16384] != before[at:at + 16384]:
                file.seek(at)
                file.write(contents[at:at + 16384])
    if sys.argv[1].endswith("/ReniumEngine"):
        sys.exit()  # prepare.sh signs the app with it
    subprocess.run(["codesign", "--force", "--sign", "-", sys.argv[1]], check=True)
