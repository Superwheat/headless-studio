# Keep MinGW's default script but put constructor and destructor addresses in
# .rdata. Relocating them in .text would require modifying executable code.
1,/^===/d
/^===/,$d
/___CTOR_LIST__ = /,/KEEP (.*\.fini)/ {
    /\.fini/! { H; d; }
}
/^    \*(\.rdata)$/ { x; p; x; }
