"""Write the English texts of Studio's interface in the form that view.mm asks, as renium-prep does.

The file has where the second table begins. A table has where each of its rows begins and where the
last one ends, and the rows by their key: key, NUL, text, NUL."""
import csv
from pathlib import Path
import struct
import sys
import zlib

program = Path(sys.argv[1]).read_bytes()


def number(at, kind="I"):
    return struct.unpack_from(">" + kind, program, at)[0]


def address(at):
    """The register that an ADRP and an ADD here set, and to what."""
    x, y = struct.unpack_from("<II", program, at)
    if x & 0x9f000000 != 0x90000000 or y & 0xffc00000 != 0x91000000 or x & 31 != y >> 5 & 31:
        return None, 0
    pages = x >> 29 & 3 | x >> 3 & 0x1ffffc
    return x & 31, (at & ~4095) + ((pages ^ 0x100000) - 0x100000) * 4096 + (y >> 10 & 4095)


def resources():
    """Where Qt's lists of files are: a call with version 3, the tree, the names and the contents."""
    at = -1
    while (at := program.find(b"\x60\0\x80\x52", at + 1)) >= 0:  # mov w0, #3
        found = dict(address(near) for near in range(at - 32, at + 32, 4)) if at % 4 == 0 else {}
        tree = found.get(1, 0)
        # The first entry is a folder without a name, and the second is in it.
        if {2, 3} <= found.keys() and program[tree:tree + 6] == b"\0\0\0\0\0\2" and number(tree + 10) == 1:
            yield tree, found[2], found[3]


def files(tree, names, contents, node=0, path=""):
    at = tree + 22 * node
    if number(at + 4, "H") & 2:  # a folder
        first = number(at + 10)
        for child in range(first, first + number(at + 6)):
            name = names + number(tree + 22 * child)
            text = program[name + 6:name + 6 + 2 * number(name, "H")].decode("utf-16-be")
            yield from files(tree, names, contents, child, path + "/" + text)
    else:
        yield path, contents + number(at + 10)


def table(rows, column):
    """Studio formats a text without arguments: two braces make one, and nothing comes of a text with
    a gap to fill."""
    texts = {}
    for row in rows:
        text = row[column].replace("{{", "\1").replace("}}", "\2")
        if text and "{" not in text and "}" not in text:
            texts[row[0]] = text.replace("\1", "{").replace("\2", "}")
    lines = [f"{key}\0{texts[key]}\0".encode() for key in sorted(texts)]
    ends = [4 * len(lines) + 4]
    for line in lines:
        ends.append(ends[-1] + len(line))
    return struct.pack(f"<{len(ends)}I", *ends) + b"".join(lines) + bytes(-ends[-1] % 4)


tables = {}
for place in resources():
    for path, at in files(*place):
        if path in ("/AllStringsUntranslated/AllStringsUntranslated.csv", "/AllStringsTranslated/studio_translations.csv"):
            head, *rows = csv.reader(zlib.decompress(program[at + 8:at + 4 + number(at)]).decode().splitlines(True))
            if head[0] == "Key" and head[-1] == "en-us":
                tables[path] = table(rows, len(head) - 1)
own, english = (tables[path] for path in sorted(tables, reverse=True))
sys.stdout.buffer.write(struct.pack("<I", 4 + len(own)) + own + english)
