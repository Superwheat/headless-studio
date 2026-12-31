"""maths.py FILE.asm..: AMD's win-libm in the words llvm-ml knows. An operand of 16 bytes says so, tables are labels, constants are data."""
import re
import sys

WIDE = r"v?(?:movap[ds]|andn?p[ds]|x?orp[ds]|mulp[ds]|addp[ds]|subp[ds]|pandn?|por|pxor|p(?:add|sub)[dq]|fn?m(?:add|sub)\d+p[ds])"
for path in sys.argv[1:]:
    s = open(path, encoding="latin-1", newline="").read().replace("\r", "")
    s = re.sub(r"(?im)^(\s*)\.const\b", r"\1.data", s)
    s = re.sub(r"(?m)^(__log10_\d+_(?:lead|tail)):\s+DD", r"\1 DD", s)
    s = s.replace("PROC PRIVATE FRAME", "PROC FRAME")
    # Forward references in remainder_piby2f_forC would otherwise need relocations in .text.
    s = re.sub(r"(?m),(L__2_by_pi_bits|L__piby2)$", r",[rip + \1]", s)
    s = re.sub(r"(?im)^(\s*movd\s+xmm\d+\s*,\s*)(L_\w+)", r"\1DWORD PTR \2", s)
    s = re.sub(rf"(?im)^(\s*{WIDE}\s+xmm\d+\s*,\s*(?:xmm\d+\s*,\s*)?)(?:[DQ]WORD PTR\s+)?(?!xmm|XMMWORD)([_L]\w*(?:\s*\+\s*\w+)?|\[[^\]]*\])", r"\1XMMWORD PTR \2", s)
    # Does the processor have fused multiply-add? Windows asks once at the start, here Wine has asked (see maths.c).
    s = re.sub(r"(?m)^EXTE?RN\s+__use_fma3_lib:DWORD", "", s)
    s = re.sub(r"cmp\s+DWORD PTR __use_fma3_lib, 0", "mov r11d, 7FFE029Ch\n    cmp BYTE PTR [r11], 0", s)
    # The sign of minus infinity is gone from edx here, and Windows gives 0.
    s = re.sub(r"(?m)^(Lexpf_x_is_inf_or_nan:)$", r"\1\n    movd edx, xmm0", s)
    open(path, "w", encoding="latin-1", newline="").write(s)
