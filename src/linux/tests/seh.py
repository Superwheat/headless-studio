# Finds guarded blocks (__try/__except) after whose fault some path still reads a register that the fault has destroyed
# (patch 0065). Whether the path can be taken it doesn't know. Needs capstone and pefile.
#   python3 seh.py WINE/lib/wine/x86_64-windows
import os, struct, sys
import capstone, pefile
from capstone.x86 import X86_OP_IMM, X86_OP_REG

md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
md.detail = True
FULL = {}
for full, parts in {'rcx': 'ecx cx cl ch', 'rdx': 'edx dx dl dh', 'r8': 'r8d r8w r8b', 'r9': 'r9d r9w r9b',
                    'r10': 'r10d r10w r10b', 'r11': 'r11d r11w r11b'}.items():
    for name in [full] + parts.split(): FULL[name] = full
for n in range(6):
    for kind in 'xmm', 'ymm', 'zmm': FULL[f'{kind}{n}'] = f'xmm{n}'
ALL = frozenset(FULL.values())

def scan(path):
    pe = pefile.PE(path, fast_load=True)
    if pe.FILE_HEADER.Machine != 0x8664: return 0, []
    image = pe.get_memory_mapped_image()
    base = pe.OPTIONAL_HEADER.ImageBase
    names = {}
    pe.parse_data_directories([pefile.DIRECTORY_ENTRY['IMAGE_DIRECTORY_ENTRY_EXPORT']])
    if hasattr(pe, 'DIRECTORY_ENTRY_EXPORT'):
        for e in pe.DIRECTORY_ENTRY_EXPORT.symbols:
            if e.name: names.setdefault(e.address, e.name.decode())
    d = pe.OPTIONAL_HEADER.DATA_DIRECTORY[3]
    blocks, found = 0, []
    for at in range(d.VirtualAddress, d.VirtualAddress + d.Size - 11, 12):
        begin, end, info = struct.unpack_from('<III', image, at)
        if not begin or info + 4 > len(image): continue
        flags, _, codes, _ = image[info:info + 4]
        if not (flags >> 3) & 1: continue
        data = info + 4 + ((codes + 1) & ~1) * 2 + 4
        if data + 4 > len(image): continue
        count = struct.unpack_from('<I', image, data)[0]
        if not 0 < count < 64 or data + 4 + 16 * count > len(image): continue
        scopes = [struct.unpack_from('<IIII', image, data + 4 + 16 * i) for i in range(count)]
        if not all(begin <= b <= e <= end and (not t or begin <= t < end) for b, e, h, t in scopes): continue
        code = {}
        for i in md.disasm(bytes(image[begin:end]), begin): code[i.address] = i
        for b, e, h, target in scopes:
            if not target: continue
            blocks += 1
            seen, work, bad = set(), [(target, ALL)], None
            while work and not bad:
                pc, lost = work.pop()
                while lost and (pc, lost) not in seen and pc in code:
                    seen.add((pc, lost))
                    i = code[pc]
                    reads, writes = i.regs_access()
                    reads = {FULL.get(i.reg_name(r)) for r in reads} - {None}
                    writes = {FULL.get(i.reg_name(r)) for r in writes} - {None}
                    ops = i.operands
                    if i.mnemonic in ('xor', 'pxor', 'xorps', 'xorpd', 'sub', 'vpxor', 'vxorps') and \
                       len({o.reg for o in ops if o.type == X86_OP_REG}) == 1 and all(o.type == X86_OP_REG for o in ops): reads = set()
                    if i.mnemonic.startswith('push'): reads = set()
                    if reads & lost: bad = (pc, i, sorted(reads & lost)); break
                    lost = lost - writes
                    if i.mnemonic == 'call': break
                    if i.mnemonic.startswith('ret') or i.mnemonic in ('int3', 'ud2', 'int'): break
                    if i.mnemonic.startswith('j'):
                        if ops[0].type != X86_OP_IMM: break
                        work.append((ops[0].imm, lost))
                        if i.mnemonic == 'jmp': break
                    pc += i.size
            if bad: found.append((begin, names.get(begin, '?'), bad[0], f'{bad[1].mnemonic} {bad[1].op_str}', ' '.join(bad[2])))
    return blocks, found

total = hit = 0
for folder, _, files in os.walk(sys.argv[1]):
    for name in sorted(files):
        if not name.endswith(('.dll', '.exe', '.drv', '.sys', '.ocx', '.cpl', '.acm', '.ax')): continue
        path = os.path.join(folder, name)
        if os.path.islink(path) and not os.path.exists(path): continue
        try: blocks, found = scan(path)
        except pefile.PEFormatError: continue
        total += blocks; hit += len(found)
        for f in found: print(f'{name}+{f[0]:#x} {f[1]}: at {f[2]:#x} {f[3]}  [{f[4]}]')
print(total, 'guarded blocks,', hit, 'read a destroyed register')
