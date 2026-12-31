# python3 linux/tests/relocations.py /path/to/renium-engine
# A base relocation in executable code requires execmod on Rocky Linux 9.
from pathlib import Path
import sys
import pefile

root = Path(sys.argv[1])
bad = False
for folder in (root / "wine/lib/wine/x86_64-windows", root / "windows"):
    for path in sorted(folder.iterdir()):
        if path.suffix not in (".dll", ".exe", ".drv"): continue
        image = pefile.PE(str(path), fast_load=True)
        image.parse_data_directories([pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_BASERELOC"]])
        for block in getattr(image, "DIRECTORY_ENTRY_BASERELOC", []):
            section = image.get_section_by_rva(block.struct.VirtualAddress)
            if section.IMAGE_SCN_MEM_EXECUTE and any(e.type for e in block.entries):
                print(f"{path.name} needs a code relocation at page {block.struct.VirtualAddress:#x}")
                bad = True
        image.close()
sys.exit(bad)
