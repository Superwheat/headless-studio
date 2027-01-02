"""Fit our adapter, view.mm, to the Studio at hand.

    layout.py --prepare STUDIO FINDER    change the private copy, and print what clang has to know
    layout.py STUDIO FINDER              only say what this Studio lacks
    layout.py --write STUDIO FINDER      write layout.txt anew, from Studio 0.751.0.7511598
    layout.py --words STUDIO COPY OUT    list the instructions of Roblox's that the copy has no more

All addresses here and in view.mm are those of 0.751.0.7511598. FINDER is layout.cpp, which finds
the functions around them in another Studio by what they do. Every saving stands for itself: what
it needs follows from view.mm, the functions of ours that a changed place leads to and all that
these use in turn. Where one of Studio's functions is missing, or a field or register that ours use
has moved, that saving is left out and the rest stays. Ends with 20 if the adapter itself does not fit.

To add something: put the address into view.mm and into the lists below, then run --write."""
from bisect import bisect_left
from hashlib import sha256
from pathlib import Path
from types import SimpleNamespace
import marshal
import re
import struct
import subprocess
import sys

BASE = 0x100000000
IMPORT = 0x8924a88  # QWidget::actions, which view.mm answers
STUBS = {
    0x891da68: "__ZN11QListWidget10insertItemEiP15QListWidgetItem", 0x891dce4: "__ZN11QMetaObject10ConnectionD1Ev",
    0x891f16c: "__ZN15QTreeWidgetItem21setFirstColumnSpannedEb",
    IMPORT: "__ZNK7QWidget7actionsEv", 0x891e77c: "__ZN12QResizeEventC1ERK5QSizeS2_", 0x8926d2c: "_mmap", 0x8926210: "_dispatch_async",
    0x89253e8: "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE6appendEPKcm",
    0x89254b4: "__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEaSERKS5_",
    0x89271b8: "_pthread_cpu_number_np", 0x8925f28: "___ulock_wait",
    0x89262b8: "_dispatch_resume", 0x892630c: "_dispatch_source_create", 0x8926e40: "_objc_alloc",
}
# What an ADRP and ADD at the second address give, plus a distance: a method's slot or a member.
DATA = {
    0xc826b40: (0x597b164, 376), 0xc8269f8: (0x597b164, 48), 0xc8269a0: (0x597b6f4, 0), 0xcc3f798: (0x560c41c, 528),
    0xcb17568: (0x3b06304, 0),
    0xca461f0: (0x2980b88, 0), 0xca46098: (0x2982bb8, 8), 0xca46108: (0x2982de0, 8),
    0xc6cb748: (0x68284, 0),
    0xc6c5250: (0x42e30d4, 0), 0xcb75a88: (0x42e3088, 0), 0xc6db598: (0x177b04, 24), 0xc81bd08: (0x8384c0, 360),
    0xc8b8ca8: (0xb2fc94, 8), 0xca31aa8: (0x235d024, 0), 0xc997400: (0x495b128, 16), 0xca064f0: (0x186fe6c, 0),
    0xce63308: (0x8693338, 32),
    0xcb83288: (0x44bd374, 0), 0xcb83740: (0x44bf854, 80), 0xcbab650: (0x484e5a0, 0), 0xcbab918: (0x484e884, 0),
    0xcbdd27e: (0x4e13c30, 6), 0xcad8560: (0x33f23c0, 80), 0xcad89e0: (0x33fc71c, 80), 0xcc2ce10: (0x5245c98, 0),
    0xcc388c0: (0x5484044, 376), 0xcc38950: (0x5484044, 520), 0xcc38cd8: (0x548477c, 0), 0xcccc7a8: (0x65d314c, 48),
    0xcccc7b0: (0x65d314c, 56), 0xcccd770: (0x65f6740, 0), 0xccd3d28: (0x663be58, 0x178), 0xcf95170: (0x81730c0, 0),
    0xd14b9c8: (0xcfb320, 0xa8), 0xd1ee800: (0x2f290cc, 0), 0xd3cb470: (0x65d320c, 0), 0xc7e1970: (0x63ef224, 0x1f0), 0xc7e1b68: (0x63ef224, 0x3e8), 0xc94f1a0: (0xe81de8, 0x1f0),
    0xc78dc80: (0x512534, 0x1f0), 0xc9ea610: (0x1394e74, 0x2f0), 0xc71dad8: (0x38ba0c, 8), 0xc79cd90: (0x5b47750, 0x178), 0xccb0a90: (0x62cea58, 0x180),
    0xc7f30b8: (0x706735c, 0x1f0), 0xcd490d0: (0x7066124, 0x18), 0xcd49180: (0x7066a68, 0x18), 0xcb7ef40: (0x4454b34, 0x10), 0xcbb5990: (0x4974e78, 0x138), 0xcbb5998: (0x4974e78, 0x140), 0xcc23400: (0x50f5aec, 0x20), 0xc781150: (0x37aa54, 0x3e0), 0xc780f68: (0x37aa54, 0x1f8), 0xc91f680: (0x522db88, 0x3e0),
    # MicroProfiler resize request, client and state, from idle and disconnect.
    0xcf13478: (0x30b6f68, 0), 0xd21e460: (0x30a4118, 0xe0), 0xd453550: (0x30a4068, 0),
    0xd6c2239: (0x309f4b4, 0), 0xd6c2238: (0x309f4c8, 0),
    0xcee8150: (0x743d168, 0), 0xcd92098: (0x743d5c8, 0x70),
    0xce46dd0: (0x8395b90, 0), 0xccfa288: (0x6ae9fd8, 0x38), 0xccfa298: (0x6ae9fd8, 0x48),
    0xce418d8: (0x82a0c9c, 8), 0xce41a50: (0x82a13ac, 0), 0xce41c00: (0x82a0e10, 0), 0xce41c08: (0x82a104c, 0),
    0xc98a848: (0x10292c, 0), 0xd264a00: (0x42d1668, 0), 0xd3e3eb0: (0x727fcb0, 0), 0xc724110: (0x4645d38, 0), 0xcd720b0: (0x4645da4, 0),
    0xca020b8: (0x173c760, 88), 0xca4a2b0: (0x2a6e0c0, 0x68), 0xc6cbe48: (0x711f8, 0), 0xca44e48: (0x290791c, 0),
    0xcf4f630: (0x4471480, 0),  # the graphics level to draw at instead of Studio's own, or 0
    0xcc3eb50: (0x55ee5d8, 0), 0xcc3d200: (0x55b9e38, 0),  # who gets the maps of a material and of the ground
}
# The first method of the classes that ours only compare with.
FIRST = {0xc997400: 0x1091bb0, 0xcb83288: 0x44bd824, 0xcbab650: 0x484e5d8, 0xcbab918: 0x484e8c4,
         0xcc2ce10: 0x5245cd8, 0xcc38cd8: 0x54847b4}
# The end of a server test reaches every Studio by a message of this name.
TEXTS = {0xbdcba30: b"EndTestFromAction"}
# The methods of the view that ours stand for or call, by their number.
VIEW = {
    2: 0x5469770, 9: 0x546924c, 10: 0x546b1a8, 12: 0x54722ec, 19: 0x5479154, 20: 0x547c4b8, 22: 0x5476a94, 25: 0x547825c,
    26: 0x5478264, 31: 0x5474950, 33: 0x5474968, 36: 0x547dbbc, 37: 0x5481bac, 38: 0x5481bd8, 44: 0x5471c48,
    47: 0x5474994, 48: 0x547dbcc, 49: 0x548253c, 69: 0x5474934,
}
PACK_REPLIES = {0x449f404: 0x170, 0x449f474: 0x170, 0x449fc58: 0x188, 0x449fcc8: 0x170}
# Calls that come to view.mm instead, and what they call. One too far away goes `via` another place.
CALLS = {
    0x518d030: 0x26a148,
    **dict.fromkeys(PACK_REPLIES, 0x6dec),
    0x53b4794: 0x53b47ac, 0x55f5280: 0x55efdd4,  # answer for a texture and request for the original
    0x640dc: 0x70fe8, 0x6415c: 0x6ac88, 0x5471c64: 0x642dc,  # a file is counted and asked for, and whether all have come
    0x4776758: 0x44bc0b4, 0x477bdb8: 0x44bc0b4, 0x477be98: 0x44bc0b4, 0x477de08: 0x44bc0b4, 0x477e474: 0x44bc0b4,  # what a debugger tells
    0xc1c67c: 0xc1aacc, 0xc1c740: 0xc1aacc,  # Stats.SceneTriangleCount and SceneDrawcallCount
    0x4f4046c: 0x4f3ff14, 0x4f404e8: 0x4f3ff14,  # Stats.DataReceiveKbps and DataSendKbps
    0x4f405b8: 0x4f3ff14, 0x4f406d4: 0x4f3ff14, 0x4f405e8: 0x4f401cc, 0x4f40704: 0x4f401cc,
    0x6388340: 0xd2c68c, 0x638c318: 0x638aff4, 0x638c628: 0x638aff4,
    0x3b2143c: 0x3b0cd20, 0x3b063b4: 0x3af9594, 0x4678c30: 0x46786d8, 0x4678f7c: 0x42d7234, 0x4678fc8: 0x42d7234, 0x47fd088: 0x4801394,
    0x69eb284: 0x3113bdc, 0x69ebc04: 0x3113bdc, 0x6a30f34: 0x4ac7718,
    0x5588d1c: 0x559ec94, 0x54bc13c: 0x557f2b0, 0x5588d00: 0x5589898, 0x217e38: 0x218280, 0x37afc0: 0x1c7728, 0x3614c4: 0x361778, 0x81c41ec: 0x81c2728, 0x4848470: 0x59d043c,
    0x1d8c1b0: 0x1d7d620, 0x1d8c1d4: 0x1d7d620,
    0x4976450: 0x4977be4, 0x50fdcf4: 0x4977be4, 0x50fdd1c: 0x4977be4,  # the tasks of a place
    0x857c7d4: 0x89262b8, 0x857cbe0: 0x2f280e0, 0x1e74344: 0x72781ac,
    0x288cc88: 0x1e5c788, 0x1e92434: 0x1e92460,
    0x6adf894: 0x343e4a8, 0x6adfb5c: 0x343e4a8, 0x6adfdc0: 0x343e4a8,
    0x179680: 0x18a5d8,
    0x7141830: 0x71418d4, 0x4b94a80: 0x2d73fd8,
    0x186499c: 0x25c3a4c, 0x18718d4: 0x186cb8c, 0x187193c: 0x187219c,
    0x186cfa4: 0x18756b0, 0x187738c: 0x18756b0, 0x1877418: 0x18756b0, 0x187dd6c: 0x1871034,
    0x2372494: 0x2371370, 0x1e73f14: 0x1e74ba0, 0x2373c40: 0x2371e6c, 0x82a0cf4: 0x82a0df4,
    0x82a0268: 0x82a0420, 0x82a3b84: 0x82a0420, 0x2a4426c: 0x867f0b0,
    # A script that is to stand still, at a breakpoint or a step and at an error, and when it does and goes on.
    0x46c9078: 0x48318f0, 0x46c92e8: 0x48318f0, 0x46ca06c: 0x48318f0, 0x46c6384: 0x483636c, 0x46ca50c: 0x483636c,
    0x483f044: 0x89254b4, 0x483f104: 0x3bc90e4,
    # A model's changed streaming mode, and a player's character that leaves and comes.
    **{site: 0x6aee048 for site in (0x6960dd4, 0x69bd184, 0x6af0bd8, 0x6af0c9c)},
    0x6af0bc8: 0x6aee14c, 0x6af0c88: 0x6aee14c,
    0x30b6758: 0x30a063c, 0x2980ba0: 0x47bec50, 0x2983a88: 0x29801e8,
    0x2a6d92c: 0x8597444, 0x62efba8: 0x5be9bc, 0x62f15b0: 0x5be9bc,
    0x62f4bc0: 0x5be9bc, 0x48035a4: 0x47bad10, 0x518d848: 0x5186b8c, 0x8598a78: 0x5452ec0, 0x6388834: 0x4479044,
    0x6402a4c: 0x6407388,
    0x63b8304: 0x53d34c, 0x63bc408: 0x53d34c, 0x63bff44: 0x53d34c,  # how big the text of a label, a button and a box is
    # A click or a finger looks for its letter in a box.
    **{site: 0x53dec0 for site in (0x63f7044, 0x63f7e70, 0x63f7edc, 0x63f7fb8, 0x63f8768)},
    **{site: 0x63f72fc for site in (0x63f7114, 0x63f8040, 0x63f8198, 0x63f82b0, 0x63f8a3c, 0x63f9158)},
    0x7ab42b4: 0x1397060, 0x7a30098: 0x1397060, 0x7ac6560: 0x7ac2044, 0x7aadd1c: 0x44bd53c, 0x7a85a40: 0x44bd53c,
    0x83c0ca0: 0x83c0780, 0x83ca678: 0x83c12c4,
    0x15c1e18: 0x891dce4, 0x497fe84: 0x2fd4ca0, 0x2a203c0: 0x2586620, 0x4980348: 0x2fd4ca0,
    0x4980514: 0x2fd4ca0, **{site: 0x2fd646c for site in (0x2fd70c8, 0x2fd7154, 0x2fd71e8, 0x2fd8a5c, 0x2fde958)},
    0x2fd6750: 0x2fd8490, 0x2fd8890: 0x2fd8490, 0x2fd6b94: 0x2fd82b8, 0x2fd8680: 0x2fe3f20,
    0x2fd64bc: 0x2fd6d6c, 0x2fd6be0: 0x2f6f048, 0x2f3c134: 0x89271b8, 0x2f7ebd0: 0x2f7f818, 0x6592528: 0x497e820,
    0x3084948: 0x42eb700, 0x3084a90: 0x42eb8c4, 0x3084b1c: 0x42eb8c4,
    0x65d31f0: 0x497e820, 0x65d32d8: 0x497e820, 0x4b7595c: 0x4b8d960, 0x4b769f8: 0x4b75764, 0x4b9a9f0: 0x4b9be14, 0x4b9a424: 0x4b99e74, **{site: 0x49ec518 for site in (0x49edbe4, 0x49edff0, 0x49ee110)}, **{site: 0x589b1c8 for site in (0x589a39c, 0x589a3dc, 0x589a4b0, 0x58a1184)}, 0x63aa1e0: 0x58a07d8, 0x58a0e9c: 0x58a0964, 0x63a936c: 0x58a0964, 0x63a932c: 0x58a09b8, 0x523bb80: 0x63d6ce0, 0x523bba8: 0x63d6ce0, 0x5dd40cc: 0x5dcb0bc, 0x5d5b168: 0x5d5ba98, 0x5d5b18c: 0x5d99a70, 0x5d5b198: 0x2b3f8c, 0x5d5b1dc: 0x2b7f80,
    **{site: 0x5b7b56c for site in (0x51872ec, 0x51887fc, 0x5188da8)}, 0x62d47b0: 0x62d33d0, 0x42c9054: 0x42c8e2c, 0x2f3b6b8: 0x8926d2c,
    0x4b767a8: 0x4b761a0, 0x42e1e80: 0x42bb684,
    0x2268bc4: 0x2f969c8, 0x2277880: 0x2f969c8, 0x2f2838c: 0x8925f28, 0x744152c: 0x743da08, 0x7349c78: 0x534da0, 0x203b744: 0x663e324, 0x477cb70: 0x47722b4,
    0x33f6978: 0x42d7a6c, 0x33f7de8: 0x42d7a6c,
    # curl_multi_info_read, twice, the removal and the adding of a web request, and how many go at once.
    0x33f823c: 0x351e584, 0x33f84a4: 0x351e584, 0x33f4968: 0x351d498, 0x33f46ac: 0x351cde8,
    0x33b7cb0: 0x33e68ac, 0x33b7cc0: 0x33e68bc,
    0x6a1227c: 0x2f5f844, 0x6a12338: 0x2f5f844,  # the kind of creator and of chat that a test's player joins with
    # Whether a linked script may load its source, what it gets, and the wait for those of a whole place.
    0x4747d14: 0x753e0, 0x4747e48: 0x4747804, 0x4748d54: 0x4747804,
    **{site: 0x47467dc for site in (0x4b4273c, 0x4b42e24, 0x4b43224, 0x838e2f8, 0x838e5c4, 0x838e8e4)},
    0x46184d4: 0x4619bc4, 0x38697ec: 0x42d7c04, 0x51256a8: 0x512d710, 0x33af254: 0x51b8, 0x2fbd10c: 0x51b8,
    0x3669bb8: 0x89253e8, 0x3687b20: 0x3665fd0, 0x3687b2c: 0x3665fd0, 0x36884f4: 0x365b834, 0x85549f0: 0x8555b08,
    0x8554b24: 0x8555b08, 0x8554d44: 0x8555b08, 0x670713c: 0x89253e8,
    0x854f33c: 0x855026c, 0x854fa80: 0x855026c, 0x854fac4: 0x855026c, 0x854fb08: 0x855026c, 0x854fbb0: 0x855026c, 0x854fc0c: 0x855026c,
    0x3684ae0: 0x42d7680, 0x368473c: 0x42d7680, 0x3689248: 0x42d7680,
    0x3684b0c: 0x51b8, 0x3687b14: 0x51b8, 0x3687f04: 0x51b8,
    # What the touch service asks the time for: a finger's start, three times for a tap, twice for
    # a long press, and the way for a speed.
    **{site: 0x42e8e5c for site in (0x58bcf9c, 0x58bd5ec, 0x58bd62c, 0x58bd66c, 0x58bd920, 0x58be93c, 0x58beb30)},
    0x681c4: 0x6a54c, 0x682a4: 0x6dec, 0x5378a0: 0x30f9d58, 0x540dec: 0x3884be4, 0x2036a0: 0x42d7680, 0x1801c: 0x42d7680,
    0x25a114: 0x42d7680, 0x51262ec: 0x512cb18, 0x391d5dc: 0x391d654, 0x5452b28: 0x4465dc4, 0x44cc8d0: 0x44cd04c,
    0x75b8d60: 0x75c77c0,
    0x854f410: 0x7c02408, 0x854f440: 0x106ca3c,
    0x44cc8ec: 0x44d14d8, 0xebc1c4: 0x67c0, 0xebc1f0: 0x67c0,
    # Enabling ChangeHistoryService on entry to Edit, disabling it, and playing a step.
    0x1562dd8: 0x4c96b80, 0x1563a0c: 0x4c96b80, 0x1563a94: 0x4c96b80, 0x4c96bc4: 0x4c96fa0,
    0x4c97ac0: 0xa18790, 0x4c981f4: 0xa175b8, 0x4c98440: 0xa175b8, 0x4c986f4: 0xa175b8,
    0x4c97f74: 0x4c99234, 0x4c98d34: 0x4c99234, 0x4c9de10: 0x4c99234,  # what notes where parts are before a run
    0x4c99a58: 0x4c9d264, 0x4c9d150: 0x4c9d264, 0x4c98154: 0x4c99c44, 0x4c9d808: 0x4c99c44, 0x4c9dc10: 0x4c99c44,
    0x8172f70: 0x7422798, 0x7423294: 0x7422cc4,
    0x3cd0f64: 0x3cd9214, 0x73b7368: 0x8926210, 0x47d5f64: 0x47d38ec, 0x7a10d94: 0x42d7680, 0x7a10dac: 0x42d7680,
    0x1875974: 0x4baf4a0, 0x18759ac: 0x4bb2618, 0x4bae974: 0x4baf3d8, 0x4749538: 0x35d7e44, 0x4749588: 0x361cee8,
    0x4801228: 0x47493d4, 0x3244: 0x2568410, 0x256c33c: 0x8376030,
    0xb434: 0x7346cac, 0x3a48: 0x4645e10,
    0x637cff0: 0x42e369c, 0x637d07c: 0x42e369c, 0x639802c: 0x42e369c, 0x63980b8: 0x42e369c,
    0x1892c4: 0x4b690f0, 0x8509d64: 0x4eb1444, 0x2fd6ba8: 0x341104, 0x2fde9f0: 0x341104, 0x4b76c6c: 0x3676b04, 0x4b778c8: 0x3676b04,
    0x7dde444: 0x5989c38, 0xe00a30: 0xe00a8c, 0xe00774: 0xdff1ec, 0x69559dc: 0x6930a50, 0x6acf344: 0x6930a50,
    0x482d380: 0x47bf4a4, 0x2954af4: 0x294a478,
    0x4740268: 0x4740c60, 0x4742df4: 0x4740c60, 0x473f0c4: 0x3396570, 0x473f2cc: 0x4810314, 0x2f70840: 0x42dcff8, 0x715ef68: 0x3a24708,
    0x3824cc: 0x3824e8, 0x3810e0: 0x21c150, 0x513a0b4: 0x4af3e38, 0x5c1d944: 0x5c1e538,
    0x138c4b4: 0x13831d8, 0x139920c: 0x13831d8,
    0x2f6f064: 0x2f6ef68, 0x62cdb38: 0x62d38a0, 0x62cdb64: 0x62d3a34,
    0x62bacb8: 0x62bae68, 0x62bbc8c: 0x62bbe3c, 0x62bcc64: 0x62bce14, 0x62bdc3c: 0x62bddec,
    0x7a110a8: 0x42d7680, 0x4eb0660: 0x4eb07bc, 0x36d770: 0x3b68dd4, 0x5124a88: 0x42d627c, 0x5124dd8: 0x42d627c,
    0x2347fc: 0x2b631c, 0x234864: 0x2b631c, 0x234910: 0x2b631c,  # a joint leaves the world
    0x1f09be0: 0x847421c, 0x231bc98: 0x847421c, 0x8482a48: 0x847421c,  # a script gets a tab
    0x8473054: 0x234934c, 0x8282a04: 0x234934c,  # and is looked up in the place on view
    0x5234138: 0x523371c, 0x5234174: 0x52348f4,  # the end of a step
    0x49af564: 0x3b98268,  # a sweep begins
    0x562dba8: 0x55f1564, 0x55ec4dc: 0x560ac80, 0x55eddc4: 0x560ac80,  # a view gets its place, an image is asked for again
    0x5472a8: 0x5462e4,  # the last row of a text makes room for its "…"
    # The uploads of new unions before a save.
    0x186f608: 0x1879274, 0x18798b4: 0x1879274, 0x187992c: 0x1879274, 0x5153e1c: 0x5152168, 0x5153f38: 0x51534b8,
    0x5bee31c: 0x5bedf14, 0x5bedc10: 0x5bedf14,  # where a part is by the joint that moves it
    0x5ba7b48: 0x2e2628, 0x5ba7b58: 0x2e2628,  # the parts of a joint under an IKControl
    0x3b68404: 0x3bc9928,  # the precise collision shape of a mesh
    0x706a660: 0x632b5e8,  # how far the reference of a UIDragDetector is turned
    # A job of GeometryService is made and ends, and the EditableMesh of a part that it reads.
    0x49a6654: 0x2f24904, 0x49a6d48: 0x49a815c, 0x49a72f8: 0x585e2c4, 0x49a7300: 0x3c8ddd8,
    0x3b6b7d4: 0x226204,  # the end of what joins solids
}
# The first of the two IsLoaded getters below keeps the caller in x9 and leaves x8 alone. The rest
# of the function that signs out never runs again (WORDS).
VIA = {0x681c4: 0x63c4304, 0x682a4: 0x63c4304, 0x640dc: 0x63c4304, 0x6415c: 0x63c4304, 0x5378a0: 0x63c4304, 0x540dec: 0x63c4304,
       0x37afc0: 0x63c4304, 0x3614c4: 0x63c4304, 0x217e38: 0x63c4304, 0x2036a0: 0x2ad9938, 0x1801c: 0x2ad9938,
       0x25a114: 0x2ad9938, 0x3824cc: 0x2ad9938, 0x3810e0: 0x2ad9938, 0x1771c: 0x2ad9938, 0x36d770: 0x63c4304, 0x179680: 0x63c4304, 0x4fccbc: 0x63c4304,
       0x2347fc: 0x63c4304, 0x234864: 0x63c4304, 0x234910: 0x63c4304, 0x234814: 0x63c4304, 0x234934: 0x63c4304, 0x33696c: 0x63c4304, 0x5472a8: 0x63c4304, 0x2d528: 0x2ad993c,
       0xb434: 0x2ad9938, 0x3a48: 0x2ad9938,
       0x1892c4: 0x2ad9938, 0x3244: 0x2ad9938, 0x383b1c: 0x2ad9938}
# A function's last call has no return address of its own. The word before it saves the caller in x9
# across the import, which uses x16.
TAILS = {
    0x63c4308: (0x91242000, 0x62af420), 0x63c55a4: (0x911a0000, 0x62af420),  # add x0, x0, #offset
    0x513cb38: (0x52800021, 0x497de54),  # mov w1, #1. Terrain marks the model as changed.
    0x64072a8: (0xf8410440, 0x6407388),  # ldr x0, [x2], #16. Text bounds after a font load.
    0x6af294c: (0xf9401400, 0x6aee14c),  # ldr x0, [x0, #40]. A model's streaming mode changed.
    0x42d0f10: (0x52800081, 0x42c0b5c),  # mov w1, #4. A server counts its flags.
    0x482d560: (0xa8c24ff4, 0x482d738),  # ldp x20, x19, [sp], #0x20. Whether a script had its time.
}
# Other instructions that come to view.mm.
INSTEAD = {
    0x63b82dc: 0x6d012beb, 0x63bc3e0: 0x6d012beb,  # stp d11, d10, [sp, #0x10]: see STARTS
    0x63f5bac: 0xa90157f6,  # stp x22, x21, [sp, #0x10]: see STARTS
    0x63853d8: 0xa90967fa,    # stp x26, x25, [sp, #0x90]: see STARTS
    0x863bfb8: 0xa90b5ff8,  # stp x24, x23, [sp, #0xb0]: see STARTS
    0x2f2978c: 0x54000180,  # b.eq to the return when the last list is empty
    0x46e3930: 0xa9402408,  # ldp x8, x9, [x0]: a callback may have no argument list
    0xd34b44: 0xf9400100,   # ldr x0, [x8]: a move may have no parts in the world
    # A script may have ended the drag. Let Studio itself load the DragDetector at its current offset.
    0x70528b0: 0xf9400008, 0x706a494: 0xf940ee60,
    **{site: 0xf940ee60 for site in (0x706d8ec, 0x706f964, 0x706fcc8, 0x706fcd8, 0x706fcf4)},
    0x4fccbc: 0x39406038,  # ldrb w24, [x1, #24]: the next part of a style's selector
    0x33696c: 0x52a7f008,  # mov w8, #0x3f800000: a union has no key for its upload
    0x234814: 0xaa1303e1, 0x234934: 0xaa1303e1,  # mov x1, x19: see RETURNS
    0x7922e50: 0xa9447bfd,  # ldp x29, x30, [sp, #64]
    0x7d96710: 0xd63f0100, 0x1cb7b58: 0xd63f0100, 0x42eb910: 0xd63f0100,  # blr x8
    0x864bfec: 0xd63f0100, 0x706a4ac: 0xd63f0100, 0x706f960: 0xd63f0100, 0x706fcf0: 0xd63f0100,
    0x4645d40: 0xf9400113,  # ldr x19, [x8]
    0x3cd0cec: 0xaa1303e8,  # mov x8, x19: see RETURNS
    0x1771c: 0xa90267fa,    # stp x26, x25, [sp, #0x20]: see STARTS
    0x727fc60: 0xa90557f6,  # stp x22, x21, [sp, #0x50]: see STARTS
    0x42c3e90: 0xa9096ffc,  # stp x28, x27, [sp, #0x90]: see STARTS
    0x62c71ac: 0xa9016ffc, 0x383b1c: 0xa9016ffc,  # stp x28, x27, [sp, #0x10]: see STARTS
    0x62c6200: 0xa9055ff8,  # stp x24, x23, [sp, #0x50]: see STARTS
    0x4c98c54: 0x7100051f,  # cmp w8, #1: see STARTS
    0x2d528: 0xa9bb67fa,    # stp x26, x25, [sp, #-0x50]!: see ASIDE
    0x312edf4: None,        # a call of UTF8String, on the version of macOS
    # Where the functions of a LocalizationTable that need its entries take the table: mov x20, x0 and so on.
    0xe01fa0: 0xaa0003f4, 0xe008d8: 0x910143fd, 0xe081c0: 0xaa0003f4, 0xe05624: 0xaa0003f4, 0xe04c34: 0xaa0003f3,
    0xe078f8: 0xaa0003f3, 0xe05c44: 0xaa0003fc, 0xe0185c: 0xaa0003f5, 0xe0126c: 0xaa0203f4, 0xe0569c: 0xaa0103f4,
    0xe01e0c: 0xaa0103f4,
}
# Ours does all of a function that starts at the word before, which saves the caller in x9 instead.
STARTS = {0x1771c: 0xd101c3ff,   # sub sp, sp, #0x70. Writes every text to a stream.
          0x63b82dc: 0xd10183ff, 0x63bc3e0: 0xd10183ff,  # sub sp, sp, #0x60. Measures a label or button.
          0x63f5bac: 0x6dbc23e9,  # stp d9, d8, [sp, #-0x40]!. Measures a text box.
          0x63853d8: 0xd10383ff,  # sub sp, sp, #0xe0. Updates a ScreenGui for hit tests.
          0x863bfb8: 0xd103c3ff,  # sub sp, sp, #0xf0. Refreshes the crash report.
          0x727fc60: 0xd10203ff,  # sub sp, sp, #0x80. Gives the descriptions of the classes.
          0x42c3e90: 0xd103c3ff,  # sub sp, sp, #0xf0. Sets a setting.
          0x62c71ac: 0x6db923e9,  # stp d9, d8, [sp, #-0x70]!. Gives the objects of an interface their places.
          0x383b1c: 0x6dbb23e9,  # stp d9, d8, [sp, #-0x50]!. Moves a part and what its joints hold.
          0x62c6200: 0xd10243ff,  # sub sp, sp, #0x90. Puts a node of an interface into another.
          0x4c98c54: 0x39456408}  # ldrb w8, [x0, #0x159]. Gives up the undo history.
# A search that all of Studio uses, and what it has to search in, by a pointer, to come to ours before
# it begins. Every other search is only told apart on the way.
ASIDE = {0x2d528: 0xd264a00}
# One function lists the cameras with its last branch, and two put a joint into the world. Ours does that
# at the first place, before the frame goes, and the branch at the second only returns.
RETURNS = {0x3cd0cec: (0x3cd0cfc, 0x3cd9214), 0x234814: (0x234824, 0x2b6324), 0x234934: (0x234948, 0x2b6324)}
# Studio's functions that look for children on behalf of a script, with the register of the instance and how
# far they look (lookInto in view.mm). They run all the time, so a few words tell first whether a package waits
# there or one is being read. Those are in a function that never runs again (WORDS).
LOOKS = {
    0x2fd3d98: (0, 0), 0xd8977c: (0, 0),  # FindFirstChild, GetChildren
    0xd870f8: (2, 2), 0xd86fac: (0, 5),  # GetDescendants, one instance and the whole
    0x2fd4658: (0, 0), 0x2fd45ac: (0, 1),  # FindFirstChildWhichIsA, FindFirstChildOfClass
    0x2fd8b08: (0, 0), 0x2fd88f8: (0, 0), 0x2fd646c: (1, 0),  # ClearAllChildren, Remove, a new parent
    0x2fd7b90: (0, 4), 0x2fdea48: (0, 4),  # Clone, Destroy
    0xd871fc: (0, 3), 0x2fd47a8: (0, 3),  # QueryDescendants, FindFirstDescendant
}
WAYS = 0x1715d00
# These calls only come to view.mm while a package is being read.
READING = (0x2fd6ba8, 0x2fde9f0, 0x4b76c6c, 0x4b778c8)
# Where Studio tells a remote event that somebody is about to listen to it (guiListens in view.mm). It raises
# all other events without arguments there too, so a few words look for our mark first.
LISTENS = 0x2c450
# Calls close to a changed place that have to be there, as what ours free comes from them.
BESIDE = {0x7922e50: {0x7922d60: 0x42d7680, 0x7922e44: 0x891da68}, 0x7d96710: {0x7d966c0: 0x42d7680, 0x7d966fc: 0x891e77c},
          0x857c7d4: {0x857c720: 0x892630c}, 0x857cbe0: {0x857cb08: 0x8926e40},
          0x4645d40: {0x4645d5c: 0x727fc5c, 0x4645dd0: 0x721cfcc}, 0x7349c78: {0x7349c80: 0x727fc5c, 0x7349c8c: 0x4e43eb4},
          0x179680: {0x179650: 0x2f24b14, 0x179740: 0x2f24be8}}
# Other instructions that show the same field, for a Studio without the first one.
ALSO = {0x46c9dcc: (0x477bffc, 0x482ee5c), 0x47bac6c: (0x47bacc4, 0x47bad54), 0x47bac70: (0x47bacc8, 0x47bad58),
        0x547566c: (0x54720d8, 0x54720ec, 0x5473570), 0x5475654: (0x61980, 0x610d4),
        0x575913c: (0x5759478,), 0x57591d4: (0x577968c,),  # caret and scroll while drawing lines
        0x5471d28: (0x559efa8,), 0x5471d2c: (0x559efac,),  # immediate lighting, also checked by terrain
        0x35f97c4: (0x35faffc,), 0x3613938: (0x3608f64,), 0x3613914: (0x360907c,),  # Luau's top and two stack sizes
        0x482d644: (0x482d658,),  # the time limit on the other arm of the flag check
        0x33f3e78: (0x33f2e40,)}  # the same request handle when setting its timeout
# Copies of shared_ptr and weak_ptr: the load we use and the null check before raising the count.
COPIES = {0xd89780: 0xd89788, 0x2fd84d8: 0x2fd84e0, 0x17965c: 0x179664, 0x50f65f8: 0x50f6600,
          0x7069c54: 0x7069c60, 0x706b7c0: 0x706b7c8, 0x706861c: 0x7068624, 0x7068688: 0x7068690,
          0x70661a0: 0x70661b0, 0xdb8a4: 0xdb8ac, 0x15c1d9c: 0x15c1da8}
RET, NOP, SAVE = 0xd65f03c0, 0xd503201f, 0xaa1e03e9  # the last is mov x9, lr
# Words that need no code of ours: address, what is there, what comes there.
SIGN_IN = {
    # Studio signs out after any login that failed, at Roblox as well.
    "a failed login ends the sign-in at Roblox": [(0x2ad9934, 0xd10183ff, RET)],  # sub sp, sp, #0x60
    # An answer to a renewal that takes more than 3 s is lost, and the sign-in with it. Wait 20 s for
    # it, and in another engine 25 s instead of 5 until this one is done.
    "a slow renewal of the sign-in is given up": [(0x8161718, 0x52817708, 0x5289c408),  # mov w8, #3000 -> #20000 (ms)
                                                  (0x8162b68, 0x52807d14, 0x52827114)],  # mov w20, #1000 -> #5000 (5 ms each)
}
WORDS = {
    **SIGN_IN,
    # A GUI with no render layer still needs to lay out its labels when their fonts arrive.
    "labels wait for rendering": [(0x6388738, 0x1a9f1508, NOP)],
    # By WaitForUserSettingsReady the test has already copied its player. The answer
    # still goes to Studio for the next test.
    "the test waits for the next player's settings": [(0x83ad1c4, 0x34000100, NOP)],
    # Keep checking each layer after 30 quiet frames. The atlas still takes every one.
    "terrain loads unused layers": [(0x55b9d30, 0x35000088, NOP)],  # cbnz w8, +16
    # Streaming XML adds a frame per parent. Give just the save task a 2 MiB stack, as for DataModel jobs.
    "nested objects exhaust the save task's stack": [(0x186d0bc, 0x52a00088, 0x52a00408)],  # mov w8, #262144 -> #2097152
    # Luau divides each page by the size of its blocks. Keep its 24 bytes of
    # headroom in both classes (16 and 32 KiB before, 14 KiB each now).
    "Luau keeps larger pages for small objects": [(0x3612280, 0x5287fd09, 0x5286fd09),
                                                  (0x3612290, 0x528ffd0b, 0x5286fd0b)],
    # As in the Windows build, TDigest can merge its samples more often.
    "statistics reserve five times their size": [(0x311cc48, 0x1e629001, 0x1e601001)],  # fmov d1, #5 -> #2
    # As in the Windows build. Three pools of the physics engine take the first whole number of records over
    # this size. 22 of 48 bytes left 96 bytes of each block unused, 24 fill it.
    "physics cells leave room in their blocks": [(site, 0x52808018, 0x52808ff8)  # mov w24, #1024 -> #1151
                                                 for site in (0x43f0cbc, 0x43f163c, 0x43f199c)],
    # Studio can map a file of its cache in place of a copy. Fonts and meshes stay long, and what is mapped from
    # a file only takes memory while it is used. EnableMmapForFileReading is off.
    # The records of connections to events come from three fixed pools of 60,000, 6.1 MiB, which keep every page they
    # ever used. Studio asks the allocator once a pool is empty. Do so from the start.
    "connections keep pools at their peak": [(0x42e42cc, 0xf100c01f, 0x1400000d),  # cmp x0, #48 -> b, past both pools
                                             (0x42e4138, 0x9400000a, 0x14000006)],  # bl the pool -> b, past it
    "cached files are copied into memory": [(0x30f9bb4, 0x36000088, NOP)],  # tbz w8, #0
    # Room for a batch of 4,096 incoming packets. Any more wait for the next read.
    "the server reserves 100,000 packet slots": [(0x39b4be0, 0xf2d0d401, 0xf2c20001),
                                                  (0x39b4be4, 0xf2e00021, NOP)],
    # As in pools.rs, use the getters' path for an object outside the replication
    # table. Skip the two CachedBitstreams per object only with both getters.
    "the server preallocates replication buffers": [
        (0x69bb354, 0xb4000160, 0x1400000b),  # cbz x0 -> b, same destination
        (0x69caccc, 0xb4000160, 0x1400000b),
        (0x69c7a68, 0x54000501, 0x14000028)],  # b.ne -> b past the pair
    # Studio queues up to 32 plugin settings. Their writer needs the main thread, which waits for
    # the place's lock while a script holds that and waits for room.
    "a plugin that saves many settings holds Studio up": [(0x1f39628, 0x52800402, 0x12800002)],  # mov w2, #32 -> #-1
    # PatchBundlerFileWatch can attach to the model, but must not start the internal Studio file
    # watcher in a public build.
    "a watcher for files of Roblox's own runs": [(0x7130468, (0x713047c, False), RET)],
    # Before it writes a place, Studio lets the service IncrementalPatchBuilder build what is left.
    # Only a command line of Roblox's own starts that service. One that a script asked for has nothing
    # to build into, which ended Studio. Go on if it was started, not if it does not build just now:
    # the build looks at that once more.
    "a save builds a patch that was never started": [(0x584f04, 0x9105e408, 0x9105e008),  # add x8, x0, #0x179 -> #0x178
                                                     (0x584f0c, 0x370002a8, 0x360002a8)],  # tbnz w8, #0 -> tbz
    # A union that is asked for its mesh outside the game, after an undo for example, finds no provider for it. Studio
    # looks for that only behind PartOperationGetMeshUsingDatamodelParameter, which is off, and ends otherwise.
    "a union outside the game ends Studio": [(0x3332c8, 0x54000181, NOP)],  # b.ne, past the check
    # The table of the pairs of parts that touch grows by 16,384 at a time once it has as many, and puts every pair in anew each time.
    "a heap of thousands of parts freezes Studio": [(0x227ffc, 0x1a8a3129, NOP)],  # csel w9, w9, w10, lo: always twice the size
    # Each piece of a union that came apart has a number. A union made anew can come apart into fewer, and then Studio
    # takes one from outside its list. It has a check for that, whose error ends only the operation, but goes round it
    # while SimCsgSplitSingleChildComponentNodes is off.
    "a union in fewer pieces than before ends Studio": [(0x49c0938, 0x54001861, NOP)],  # b.ne, past the check
    # Studio takes 1 for a cost of a path below nothing, but let through one that is no number, and then its search
    # never ended, and neither did the test. It counts as below nothing too.
    "a path whose cost is no number never ends": [(0x138ba70, 0x54000185, 0x5400018a)],  # b.pl -> b.ge
    # A camera moves with the steps of its place. Outside of one there are none, and Studio ended.
    "Camera:Interpolate outside the place ends Studio": [(0x50dd7cc, 0xb4000060, 0xb4000620)],  # cbz x0, +12 -> to the return
    # Whether a place has Team Create, that it begins and that it is off: Roblox's answer can come after
    # the place has closed, as when another editor of the experience switches it off at the same moment.
    # Studio has a getter for the open place, or none, which these three lacked.
    "an answer about Team Create after its place has closed ends Studio": [
        (0x15a00ac, 0xb4000060, 0xb4000300),  # cbz x0, +12 -> to the return
        (0x15a0498, 0x91010260, 0xaa1303e0), (0x15a049c, 0x9101a261, (0x15a0030, True)),  # mov x0, x19 and bl
        (0x15a04a0, (0x15a14dc, True), 0xb4000400), (0x15a04a4, 0xf9400c00, NOP),  # cbz x0, to the return
        (0x15a0a48, 0x91010000, (0x15a0030, True)), (0x15a0a4c, 0x9101a261, 0xb4000760),  # bl and cbz x0, to the return
        (0x15a0a50, (0x15a14dc, True), NOP), (0x15a0a54, 0xf9400c00, NOP)],
    # Nobody wears a headset here. Without a renderer this comes later than in Studio, after a
    # simulated headset has turned VR on, and would turn it off again.
    "a simulated headset does not stay on": [(0x203db28, 0xa9bb67fa, RET)],  # stp x26, x25, [sp, #-80]!
    # Nobody sees the Output panel. For every line its list formats the dates of those before it on
    # Qt's thread, for 20 seconds after 3,000 lines.
    "much output holds Studio up": [(0x1715d00, 0xd10403ff, RET)],  # sub sp, sp, #256
    # Qt keeps a persistent model index for each heading stretched over both columns,
    # even after Studio removes the row. The Properties panel is never shown.
    "Properties spans its headings": [(0x79f9ca4, (0x891f16c, True), NOP)],
    # As in the Windows build. The Insert Object menu makes one of each class for its rows, and reads
    # the descriptions of all for them. Its frequently used ones are a list, which stays empty.
    "the hidden Insert Object menu is filled": [(0x790ebb8, 0x540045c0, 0x1400022e),  # b.eq -> b, past the classes
                                                (0x79179dc, 0xd10543ff, 0xa9007d1f),  # stp xzr, xzr, [x8]
                                                (0x79179e0, 0xa90f6ffc, 0xf900091f),  # str xzr, [x8, #16]
                                                (0x79179e4, 0xa91067fa, RET)],
    # As there, too. This dialog lists the services anew for each place that opens, with their descriptions.
    # As there: the panel skips a row that it does not get. Each asks for the descriptions.
    "the hidden Properties panel has rows": [(0x79f93fc, (0x79f99b8, True), 0xd2800000)],  # mov x0, #0
    "the hidden Insert Service dialog is filled": [(0x791f500, 0x54000300, 0x14000018)],  # b.eq -> b, to the end
}
# What only works together, by our functions and the places that lead to one of them.
TOGETHER = [
    ["hitLayer", "stepHits", "updateHits"], ["stepBoxes", "findLetter", "seekLetter"], ["stepInterfaces", "textSize", "drawObjects"],
    {"noteTrails", "watchTrails", "trailProvider", "trailEvent", "stepTrail"},
    ["sampleReady", "dropSample"], ["hullPoints", "dropPoints"],
    ["readTestScripts", "cachedScripts"], ["stopTest", "scriptBegan", "endScript", "soloStarted"], ["setParent", "checkParent"],
    ["tellLeaves", "tellComes", "leavesHeard"], ["goesOnLater", "putOff"],
    ["copyLocalPlace", "preparePlace", "takePlace"],
    ["joinStorage"],
    ["storageJson", "closeStorageJson"],
    ["refreshDetails", "aboutToQuit", "saveFinalSettings"],
    ["pictureAnswer", "retryPicture"], ["countFile", "askFile", "takeFile", "filesThere"], ["placeShown", "askedAgain"],
    ["clientImage", "imageRequest", 0x682a4],
    ["packReply"],
    ["textBounds"], ["findSetting", "changeSetting"], ["readTexts", "translateText"], ["keepTable", "tellOfTable", "openTable"], ["giveDescriptions", "loadDocs", 0x4645d40],
    ["spareGroups", "takeSlot"],
    ["destroyText", "moveText", "markedChunk", "readSource"], ["moveCounters", "keepNumber"], ["givesWay", "cancelCopy", "unneeded"], ["mapStack", "putStacksAway"],
    ["moveSign", "moveAd", "moveDrag", "closePlace", "deletePlace", "dropPins"],
    ["openTab", "lockClosing"], ["uploadToFile", "endUploads", "forgetUploads", "keyUnion"],
    ["askSaved", "objectMoved", "terrainEdited", "watchEdit"], ["openScript", 0x65d31f0, 0x65d32d8, 0x6592528],
    ["lightStep", "reniumPreRender"], ["configureServer", "attachLanguage"],
    ["finishedRequest", "cancelRequest"], ["awaitLinked", "mayLoad", "giveSource", "startRequest"],
    ["addMonitor", "askMonitor", "deleteTestMonitor", "deleteEditMonitor", "awaitStep"],
    ["recording", "startRecording"], ["convertShape", "convertShapes"],
    ["emptyHistory", "historyOff", "beginRecording", "endRecording", "forgetHistory"],
    ["askTree", "writeTree", "makeChildren"], ["hearLine"], ["askTest", "saveServer", "childrenGone", "endFromAction", "watchChild"],
    ["hearServer", "deleteTest", "giveArguments", "takeResult"],
    ["noteModel", "noteModelAnew", "stepModels", "deleteModels"], ["buildTerrain", "listTerrain", "prepareTerrain"],
    ["readPatch", "readTool", "lookInto", "tellOfChild", "countModel", *LOOKS], ["watchesGui", LISTENS],
]
# Without these the view cannot do without its renderer.
NEEDED = ["makeView", "reniumImageLoaded", "reniumCapture", "reniumHeartbeat", "markLayer",
          "queueTexture"]


class Missing(Exception):
    pass


def require(ok, what):
    if not ok:
        raise Missing(what if isinstance(what, str) else f"{what:#x}")


def branch(place, target, link=True):
    span = target - place
    require(-(1 << 27) <= span < (1 << 27) and span % 4 == 0, place)
    return (0x94000000 if link else 0x14000000) | ((span // 4) & 0x3ffffff)


def page(place, register, target):
    """The ADRP for an address."""
    pages = (target >> 12) - (place >> 12) & 0x1fffff
    return 0x90000000 | (pages & 3) << 29 | (pages >> 2) << 5 | register


def goes(word, place):
    return place + (((word & 0x3ffffff) ^ 0x2000000) - 0x2000000) * 4


def shown(word, site=None):
    """The offsets or sizes that an instruction names, but for those on the stack."""
    if site == 0x863bfb4 and word & 0xffc003ff == 0xd10003ff:  # SUB sp, sp, #frame
        return [word >> 10 & 4095]
    base = (word >> 5) & 31
    if base in (29, 31) and word & 0x1f800000 != 0x12800000:
        return []
    if word & 0x3b000000 == 0x39000000:  # LDR, STR
        size = 4 if word & 0x04800000 == 0x04800000 else word >> 30
        return [((word >> 10) & 4095) << size]
    if word & 0x1f800000 == 0x11000000:  # ADD, SUB
        return [((word >> 10) & 4095) << (12 if word >> 22 & 1 else 0)]
    if word & 0x3a000000 == 0x28000000:  # LDP, STP
        scale = 2 + (word >> 30 if word >> 26 & 1 else word >> 31)
        first = ((word >> 15 & 127 ^ 64) - 64) << scale
        return [first, first + (1 << scale)]
    if word & 0x3b200000 == 0x38000000:  # LDUR, STUR and the like
        return [(word >> 12 & 511 ^ 256) - 256]
    if word & 0x1f800000 == 0x12800000:  # MOV
        return [word >> 5 & 0xffff]
    return []


def changed(word):
    """The registers that an instruction sets."""
    kind = word >> 25 & 15
    if kind & 5 == 4:
        pair = word & 0x3a000000 == 0x28000000
        loads = word >> 22 & 1 if pair else word >> 22 & 3
        moved = {word >> 5 & 31} if word & 0x3b200400 == 0x38000400 or pair and word >> 23 & 1 else set()
        return moved | ({word & 31} | ({word >> 10 & 31} if pair else set()) if loads and not word >> 26 & 1 else set())
    return {word & 31} if kind in (8, 9) or kind & 7 == 5 else set()


def setter(word, at, name):
    """Where the register was set last before this place, but for what a function's end gives back."""
    for n in range(1, 2048):
        x = word(at - 4 * n)
        if x >> 26 == 0x25 or x & 0xfffffc1f == 0xd63f0000:  # BL, BLR
            require(name >= 19, f"x{name} at {at:#x}")
        if name in changed(x) and not (x & 0x3a000000 == 0x28000000 and x >> 5 & 31 in (29, 31)):
            return at - 4 * n
    raise Missing(f"x{name} at {at:#x}")


class Adapter:
    """What view.mm says about itself."""

    def __init__(self, text):
        text = re.sub(r" *//.*", "", text).replace('extern "C" {', "namespace {").replace('extern "C" ', "")
        self.body = {}
        name = None
        head = ""
        for line in text.split("\n"):
            if name:
                self.body[name] += line + "\n"
                if line.startswith("}"):
                    variable = re.match(r"\} (\w+);", line)
                    if variable:
                        self.body[variable[1]] = self.body[name]
                    name = None
                continue
            if head or not line.startswith((" ", "namespace", "#")):
                head += line
            if head.endswith(","):  # more parameters
                continue
            plain = re.sub(r"__\w+__ ?\(\(?.*?\)\)?", "", head)
            if head.endswith("{"):
                found = re.search(r"(\w+) = \[\]|([\w~]+)\(|(?:struct|union) (\w+)|(\w+)[^\w]*\{$", plain)
                name = next(filter(None, found.groups()))
                self.body[name] = self.body.get(name, "") + head + "\n"
            elif re.match(r"[\w\[].*\(.*\{.*\}$", plain):
                self.body[re.search(r"(\w+)\(", plain)[1]] = head + "\n"
            head = ""
        self.optional = {name for name, body in self.body.items() if "lacks(" in body}
        self.methods = [(int(slot, 16), int(was, 16), ours) for slot, was, ours in
                        re.findall(r"replaceMethod\((\w+), (\w+), \(uintptr_t\)(\w+)\)", text)]
        self.variable = {int(at, 16): name for name, at in re.findall(r"uintptr_t (\w+) = base \+ (\w+);", text)}
        alias = {there: ours for ours, there in re.findall(r"(\w+)\([^()]*\) __asm__\(\"_(\w+)\"\)", text)}
        # Where a call that comes to us goes on: its label in studioCall, and the lines behind that.
        calls = self.body.pop("studioCall")
        labels = re.findall(r'"(\d+): ', calls)
        if len(labels) != len(set(labels)):
            sys.exit("view.mm has two entries of one number")
        self.label = dict(re.findall(r"FROM\((\w+), (\d+)\)", calls))
        # Only the calls through ImageButton.IsLoaded reach the second set of FROMs.
        getter = calls.split(f'"{self.label["buttonLoaded"]}: ', 1)[1]
        expected = {self.variable[site + 4] for site, via in VIA.items() if via == 0x63c4304}
        if set(re.findall(r"FROM\((\w+),", getter)) != expected:
            sys.exit("view.mm and VIA disagree on the calls through ImageButton.IsLoaded")
        self.label["touchFirst"] = self.label["touchLast"] = re.search(r"b\.ls (\d+)f", calls)[1]
        self.after, label = {None: []}, None
        for line in "".join(re.findall(r'"((?:[^"\\]|\\.)*)"', re.sub(r"FROM\(.*?\)", "", calls))).split("\\n"):
            start = re.match(r"(\d+): (.*)", line)
            if start:
                label, line = start.groups()
                self.after[label] = []
            self.after[label].append(line)
        # Nobody would look for the place that such a line goes on at.
        for label in self.after.keys() - set(self.label.values()):
            for name in re.findall(r"_(\w+)@PAGE\b", "\n".join(self.after[label])):
                if name in self.variable.values() and name not in self.label:
                    sys.exit(f"No FROM leads to {name}")
        # An address of a function that was not understood would lead anywhere.
        lost = {int(a, 16) for a in re.findall(r"base \+ (0x[0-9a-f]+)", text)}
        lost = lost.difference(self.variable, *map(self.refs, self.body))
        if lost:
            sys.exit("In no function of view.mm: " + ", ".join(map(hex, sorted(lost))))
        self.ours = {label: [alias.get(name, name) for name in re.findall(r"\bbl? _(\w+)", "\n".join(lines))
                             if alias.get(name, name) in self.body] for label, lines in self.after.items()}
        # A package needs the references and call graph, not the C++ source.
        self.calls = {}
        for name, body in self.body.items():
            plain = re.sub(r"\breplaceMethod\(\w+, \w+, \(uintptr_t\)\w+\)", "", body)
            self.calls[name] = (set(re.findall(r"\w+", plain)) & self.body.keys()) - self.optional
        self.sites = {name: self.refs(name) for name in self.body}
        self.offsets = {name: self.fields(name) for name in self.body}
        # A reference in an unreachable body would silently keep its old offset or map to NOWHERE.
        used = self.used(*(name for part in parts_of(self).values() for name in part.names))
        for refs in (self.sites, {name: told for name, (told, _) in self.offsets.items()}):
            covered = set().union(*(refs[name] for name in used))
            for name in refs.keys() - used:
                if refs[name] - covered:
                    sys.exit(f"Nothing leads to {name} in view.mm: {refs[name] - covered}")
        del self.body

    def used(self, *names):
        """Our functions that this one leads to, but for those that see for themselves whether they can."""
        found, left = set(), list(names)
        while left:
            name = left.pop()
            if name in found:
                continue
            found.add(name)
            left += self.calls.get(name, ())
        return found

    def takes(self, site):
        """The registers of Studio's that the lines of studioCall for this place use, but for arguments."""
        if site == 0x70528b0:  # x0 is the result of the preceding load from x20.
            return [20]
        if site in ASIDE:  # its first instruction, moved
            return []
        set_here, used = {8, 9} if site in STARTS else {9} if site in TAILS else set(), set()  # set by the word before or the caller
        name = "touchFirst" if CALLS.get(site) == 0x42e8e5c else self.variable[site + 4]
        for line in self.after[self.label[name]]:
            operation, _, rest = line.partition(" ")
            named = [int(n) for n in re.findall(r"\b[xw](\d+)\b", rest)]
            if operation in ("mov", "ldr", "ldp", "add", "adrp", "csel") and named:
                count = 1 + (operation == "ldp")
                used |= set(named[count:]) - set_here
                set_here.update(named[:count])
            else:
                used |= set(named) - set_here
        return sorted(n for n in used if n > 7 and n != 16 and n < 30)

    def refs(self, name):
        return {int(a, 16) for a in re.findall(r"base \+ (0x[0-9a-f]+)", self.body.get(name, ""))}

    def fields(self, name):
        """Offsets into Studio's objects, each with the place that shows it, and bare ones."""
        body = self.body.get(name, "")
        told = {(int(at, 16), int(was, 0)) for at, was in re.findall(r"\bat\((0x\w+), (\w+)\)", body)}
        # Stack frames in assembly, local buffers and tests of a known virtual method are not fields.
        body = re.sub(r'"[^"\n]*"|\bchar \w+\[\w+\]|\[\d+\] != base \+ 0x\w+', "", body)
        body = re.sub(r"\b(at|library)\(.*?\)|base \+ 0x\w+", "", body)
        bare = [n for n in re.findall(r"[-+\[{,] ?(0x[0-9a-f]+)(?=[)\]},])", body) if 16 <= int(n, 16) < 0x8000]
        return told, bare + re.findall(r"\*\)\w+\)(\[\d+\])", body)


class Studio:
    """The Studio at hand, asked for by the addresses of the proven one."""

    def __init__(self, path, finder, table, calls):
        self.single = {site: to for (_, to), site in calls.items() if site is not None}
        self.runs, self.functions, self.candidates = [], [], {}
        for line in subprocess.check_output([finder, path, table], text=True).splitlines():
            kind, *numbers = line.split()
            values = [int(n, 16) for n in numbers]
            if kind == "candidate":
                self.candidates[values[0]] = values[1]
            else:
                (self.functions if kind == "function" else self.runs).append((*values, kind))
        self.runs.sort()
        self.functions.sort()
        self.entries = {f[0]: f for f in self.functions}
        self.file = Path(path).read_bytes()  # after the finder has released its own copy
        self.stubs = stubs(self.file)
        self.code = min(self.stubs.values())  # behind Studio's own code

    def word(self, place):
        return struct.unpack_from("<I", self.file, place)[0]

    def pointer(self, place):
        return struct.unpack_from("<Q", self.file, place)[0] - BASE

    @staticmethod
    def containing(rows, site):
        i = bisect_left(rows, (site + 1,)) - 1
        require(i >= 0 and site < rows[i][0] + 4 * rows[i][2], site)
        return rows[i]

    def run(self, site):
        """The row of instructions around the site: where it was, where it is, how many, how alike."""
        return self.containing(self.runs, site)

    def function(self, site):
        """Where it was and is, how many instructions it had and has, how alike they are, of 1000, and
        how many calls agree on it."""
        return self.containing(self.functions, site)

    def address(self, site):
        """What the ADRP and ADD at the site form, or where the ADRP and LDR read."""
        try:
            p = self.place(site)
        except Missing:
            # The destructor installs the same table as the constructor. Its method
            # still has to be found independently at the expected slot.
            if site not in (0x522db88, 0x5b47750):
                raise
            p = self.place(0x5230104 if site == 0x522db88 else 0x5b47b10)
        x, y = self.word(p), self.word(p + 4)
        scale = {0x91000000: 0, 0xb9400000: 2, 0xf9400000: 3}.get(y & 0xffc00000)
        require(x & 0x9f000000 == 0x90000000 and scale is not None and x & 31 == y >> 5 & 31, site)
        pages = ((x >> 29) & 3) | ((x >> 3) & 0x1ffffc)
        return (p & ~4095) + ((pages ^ 0x100000) - 0x100000) * 4096 + (((y >> 10) & 4095) << scale)

    def place(self, site):
        if site in STUBS:
            require(STUBS[site] in self.stubs, STUBS[site])
            return self.stubs[STUBS[site]]
        if site in TEXTS:
            text = b"\0" + TEXTS[site] + b"\0"
            require(self.file.count(text) == 1, site)
            return self.file.index(text) + 1
        if site in ISLANDS:
            call, target = ISLANDS[site]
            island = goes(self.word(self.place(call)), self.place(call))
            require(island == self.place(target) or self.word(island) == branch(island, self.place(target), False), site)
            return island
        if site == 0x49af6a4:  # After the sweep loop, destroy the same temporary that the call received.
            loop, call = self.place(0x49af6a0), self.place(0x49af568) - 4
            test, add = self.word(loop), self.word(loop + 4)
            drop = self.place(0x49af654)
            require(test & 0xfff80000 == 0x37000000 and
                    loop + 4 * (((test >> 5 & 0x3fff) ^ 8192) - 8192) == self.place(0x49af57c) and
                    add == self.word(call - 4) and add & 0xffc003ff == 0x910003e0 and
                    loop + 8 == self.place(0x49af6a8) and self.word(drop) >> 26 == 0x25 and
                    self.word(loop + 8) == branch(loop + 8, goes(self.word(drop), drop)), site)
            return loop + 4
        if site not in DATA:
            was, here, _, _ = self.run(site)
            return here + site - was
        ref, distance = DATA[site]
        at = self.address(ref) + distance
        if site in METHODS:
            if METHODS[site] in self.candidates:
                # Neither the body nor its position alone suffices.
                require(self.pointer(at) == self.candidates[METHODS[site]], site)
                return at
            # Studio can have put other methods before this one.
            method = BASE + self.function(METHODS[site])[1]
            near = [n for n in range(at - 64, at + 72, 8) if self.pointer(n) + BASE == method] if distance else [at]
            require(len(near) == 1 and self.pointer(near[0]) + BASE == method, site)
            at = near[0]
        return at

    def unique(self, *words):
        body = struct.pack(f"<{len(words)}I", *words)
        p = self.file.find(body, 0, self.code)
        require(p > 0 and p % 4 == 0 and self.file.find(body, p + 4, self.code) < 0, words[0])
        return p

    def form(self, begin, end):
        """A second, exact form of a known block. Keep local branches, registers
        and fields, ignoring call distances and relocated page addresses."""
        body, pages = bytearray(), set()
        for pc in range(begin, end, 4):
            op = self.word(pc)
            rd, rn = op & 31, op >> 5 & 31
            if op >> 26 == 0x25:
                op = 0x94000000
            elif op & 0x9f000000 == 0x90000000:
                op &= 0x9f00001f
                pages.add(rd)
            elif op & 0xffc00000 == 0x91000000 or op & 0x3b000000 == 0x39000000:
                if rn in pages:
                    op &= 0xffc003ff
                if op & 0xffc00000 == 0x91000000 or op >> 22 & 1:
                    pages.discard(rd)
            body.extend(struct.pack("<I", op))
        return sha256(body).hexdigest()[:20]

    def same(self, site):
        """The place of what ours use. A function has to do mostly the same as before."""
        if site not in self.entries:
            return self.place(site)
        _, start, had, has, alike, agreed, _ = self.entries[site]
        if alike < 700 and agreed < 3:
            # The older upload routines use a different local string. Require
            # each whole routine as well as the calls checked by fit().
            uploads = {0x51534b8: "b9b0d2aadcc9b56ac7d8", 0x1879274: "3fbab290eb73f3e24df0"}
            if site in uploads and self.form(start, start + has * 4) == uploads[site]:
                return start
            # A change of register or stack layout can affect most loads in the
            # function. Count only unambiguous instruction pairs in that case.
            lo, hi = bisect_left(self.runs, (site,)), bisect_left(self.runs, (site + 4 * had,))
            paired = sum(r[2] for r in self.runs[lo:hi])
            coverage = 2 * paired / (had + has)
            require(had == has == paired or
                    had >= 24 and alike >= 600 and alike / 1000 + coverage >= 1.5, site)
        # The first surviving instruction can follow a new prologue.
        return start

    def call(self, site, target, link=True):
        """A reordered block can lose its alignment. Recover a call only if it is
        the sole one from this function to the same target in both Studios."""
        goal = self.same(target)
        try:
            p = self.place(site)
            if self.word(p) == branch(p, goal, link):
                return p, goal
            if site == 0x7a10dac and self.word(p) >> 26 == 0x25:
                # The property's shared_ptr constructor can be out of line. It stores the pointer,
                # allocates a 32-byte control block and fills the second word with it.
                data = goes(self.word(p), p)
                if (0 <= data <= self.code - 52 and self.word(p - 8) == 0x910023e0 and self.word(p - 4) == 0xaa1603e1 and
                        struct.unpack_from("<3I", self.file, data + 20) == (0xf9000001, 0x52800400, branch(data + 28, goal)) and
                        struct.unpack_from("<3I", self.file, data + 40) == (0xa9007c08, 0xa9014c1f, 0xf9000680)):
                    return data + 28, goal
        except Missing:
            pass
        if site == 0x3b6b7d4:
            # With no timing object the same result in x19 is ready at the
            # preceding destructor. It must release a shared_ptr and return.
            drop = self.place(0x3b6b7cc)
            release = goes(self.word(drop), drop)
            require(self.word(drop - 4) == 0xd100c3a0 and self.word(drop) >> 26 == 0x25 and
                    0 <= release < self.code and self.word(release) == branch(release, self.same(0x5870), False) and
                    struct.unpack_from("<5I", self.file, drop + 4) == (0x910783ff, 0xa9427bfd, 0xa9414ff4, 0xa8c357f6, RET), site)
            return drop, release
        require(self.single.get(site) == target and site not in READING, site)
        _, start, _, size, *_ = self.function(site)
        hits = [p for p in range(start, start + size * 4, 4)
                if (word := self.word(p)) & 0x7c000000 == 0x14000000 and goes(word, p) == goal]
        require(len(hits) == 1 and self.word(hits[0]) == branch(hits[0], goal, link), site)
        return hits[0], goal

    def keeps(self, site, place, name, was):
        """At the site the register holds what it did: what `was` the last to set it does so here."""
        at, (begin, start, *_) = setter(self.word, place, name), self.function(site)
        if site == 0x33696c and name == 20 and at != self.place(was):
            # The arm that reuses x20 for a string length always branches
            # past the empty-key arm. Only the latter reaches keyUnion.
            require(self.form(at, place) == "d215002c1df7d36ae8df" and
                    self.word(place - 12) == branch(place - 12, self.place(0x336a0c), False), site)
            at = setter(self.word, at, name)
        if site == 0x49a7300 and name == 8:  # Hidden result of the mesh call, anywhere aligned in this frame.
            require(start <= at == place - 4 == self.place(was) and self.word(at) & 0xffc03fff == 0x910003e8, site)
            return
        if site == 0x49af564 and name == 19 and at != self.place(was):
            # A different exit can precede this block. A shared_ptr release there uses x19, but
            # both of its branches lead to the epilogue. No path reaches the sweep from that load.
            last = at
            for pc in range(at, place, 4):
                op = self.word(pc)
                if op == RET and pc >= last:
                    break
                if op & 0x7e000000 == 0x34000000:  # CBZ or CBNZ, forward only
                    require(0 < op >> 5 & 0x7ffff < 0x40000, site)
                    last = max(last, pc + 4 * (op >> 5 & 0x7ffff))
                elif op & 0x1c000000 == 0x14000000:
                    require(op >> 26 == 0x25 or op & 0xfffffc1f == 0xd63f0000, site)  # only calls
            else:
                raise Missing(f"x{name} at {site:#x}")
            at = setter(self.word, at, name)
        run = next((r for r in self.runs if r[1] <= at < r[1] + 4 * r[2] and begin <= r[0] <= site), None)
        require(at >= start and run and run[3] == "same" and run[0] + at - run[1] == was, f"x{name} at {site:#x}")

    def field(self, site, was):
        """The offset that the instruction there shows now, or one of those that show the same."""
        if site in (0x55fb080, 0x55fb088):
            # The two images follow the pack's provider. A third, identical
            # release in the destructor can shift the alignment by one image.
            first = self.field(0x560279c, 0x2e0) + 8
            require(first + 48 == self.field(0x5602328, 0x318), site)
            drop, release = self.place(0x55fb080), self.same(0x5870)
            if self.word(drop) != 0x91000260 | first << 10:
                drop += 8
            for at, offset in ((drop, first), (drop - 8, first + 16)):
                require(self.word(at) == 0x91000260 | offset << 10 and self.word(at + 4) == branch(at + 4, release), site)
            return first + (was - 0x2e8)
        if site == 0x1d7dd70:  # Air list length. Newer Studios also check it after unlocking.
            first, last = (self.word(self.place(p)) for p in (0x1d7d788, 0x1d7dd54))
            require(first & 0xffc0001f == 0xf9400008 and first & ~31 == last & ~31 and shown(first), site)
            return shown(first)[0]
        if site in COPIES:
            # One LDP can replace the scalar and vector loads. Follow the control block,
            # always the second pointer, whether or not the object was loaded with it.
            test = self.place(COPIES[site])
            check = self.word(test)
            reg = check & 31
            count = 16 if site == 0x15c1d9c else 8
            require(check >> 24 == 0xb4 and self.word(test + 4) & ~31 == 0x91000000 | count << 10 | reg << 5, site)
            at = setter(self.word, test, reg)
            load = self.word(at)
            require(self.function(site)[1] <= at and load >> 5 & 31 not in (29, 31), site)
            require(load & 0xffc00000 == 0xf9400000 or
                    load & 0xffc00000 == 0xa9400000 and load >> 10 & 31 == reg, site)
            if count == 16:
                require(load >> 5 & 31 == 19, site)  # the indicator's owner
            control = shown(load)[-1]
            return control if site in (0x70661a0, 0x15c1d9c) else control - 8
        for site in (site, *ALSO.get(site, ())):
            try:
                kind = self.run(site)[3]
                break
            except Missing as what:
                missing = what
        else:
            if site == 0x473df4c:  # When it fits, one ADD immediate replaces MOV and ADD.
                at = self.place(0x473df48)
                add = self.word(at + 4)
                require(self.word(at) == 0x540000aa and add & 0xffc003ff == 0x91000000 and
                        at + 8 == self.place(0x473df54) and at + 20 == self.place(0x473df60), site)
                return shown(add)[0]
            if site == 0x7a2adfc:  # The pointer placed just after clearing its object, one list beyond the first.
                pair = self.word(self.place(0x7a2adf8) + 4)
                require(pair & 0xffc07fff == 0xa9007e60 and shown(pair)[0] == self.field(0x7a30090, 0x180) + 0x50, site)
                return shown(pair)[0]
            if site == 0x63f0338:  # A saved address for the object cleared at construction and released on failure.
                put, drop = self.place(0x63f02e0), self.place(0x63f033c)
                add = self.word(setter(self.word, put, 21))
                require(self.word(put) == 0x3d8002a0 and self.word(drop - 4) == 0xaa1503e0 and
                        add & 0xffc003ff == 0x91000015 and
                        shown(add)[0] + 16 == self.field(0x63f02dc, 0x590) == self.field(0x63f0330, 0x590), site)
                return shown(add)[0]
            if site == 0x3610ae0:  # The page header can be added before loading the block size.
                at = self.place(0x3610ad8)
                require(self.place(0x3610ad0) == at - 16 and self.place(0x3610ae4) == at + 4 and
                        self.word(at - 8) == 0x8b080009 and self.word(at - 4) & 0xffc003ff == 0x91000138, site)
                return shown(self.word(at - 4))[0]
            if site == 0x5471d18:  # Without the lighting check, textures go straight to the readiness test.
                at = self.place(0x5471d14) + 4
                load = self.word(at)
                require(self.word(at - 4) == RET and load & 0xffc003ff == 0xf9400100 and
                        self.word(at + 4) == branch(at + 4, self.same(0x55f080c)), site)
                return shown(load)[0]
            if site == 0x35fb008:  # LDP of the call and top followed by the check of call->top.
                add = self.place(0x35fb000)
                pair, load = self.word(add - 4), self.word(add + 4)
                require(pair & 0xffc07fff == 0xa9405a68 and shown(pair) == [self.field(0x36090a8, 0x40), self.field(0x35f97c4, 0x18)] and
                        self.word(add) == 0x910042c9 and load & 0xffc003ff == 0xf9400108 and self.word(add + 8) == 0xeb08013f, site)
                return shown(load)[0]
            if site == 0x2d54c:  # ADD before looking up the key replaces LDR with writeback.
                call = self.place(0x2d558)
                add = self.word(call - 4)
                require(add & 0xffc003ff == 0x91000000 and self.word(call) >> 26 == 0x25 and
                        self.word(call - 8) == 0xaa0003f4, site)
                return shown(add)[0]
            raise missing
        now = [was] if kind == "same" else shown(self.word(self.place(site)), site)
        require(len(now) == 1, site)
        return now[0]

    def methods(self, known):
        """The table of the view's methods around this one."""
        known = struct.pack("<Q", BASE + known)
        at = self.file.find(known)
        require(at % 8 == 0 and self.file.find(known, at + 1) < 0, "the view's methods")
        code = lambda n: 0 <= self.pointer(n) < self.code and self.pointer(n) % 4 == 0
        while code(at - 8):
            at -= 8
        methods = []
        while code(at + 8 * len(methods)):
            methods.append(self.pointer(at + 8 * len(methods)))
        require(len(methods) <= 96, "the number of the view's methods")
        return methods

    def spare(self):
        """Room for four pointers at the end of Studio's data, behind its last section."""
        at = 32
        for _ in range(struct.unpack_from("<I", self.file, 16)[0]):
            kind, length = struct.unpack_from("<II", self.file, at)
            if kind == 0x19 and self.file[at + 8:at + 24].rstrip(b"\0") == b"__DATA":
                start, size = struct.unpack_from("<QQ", self.file, at + 24)
                last = max(sum(struct.unpack_from("<QQ", self.file, section + 32)) for section in range(at + 72, at + length, 80))
                require(last <= start + size - 32, "room in __DATA")
                return start + size - 32 - BASE
            at += length
        raise Missing("__DATA")

    def view(self, before):
        """The numbers of the view's methods here, by those of the proven Studio."""
        for n in (44, 12, 22):  # The three long methods. Any one can identify the table.
            try:
                return self.match_view(before, self.methods(self.function(VIEW[n])[1]))
            except Missing as what:
                missing = what
        raise missing

    def match_view(self, before, methods):
        chains = [(0, None, None)]  # how many are in the same order, the last of them and what is before it
        for n, was in before.items():
            try:
                here = methods.index(self.function(was)[1])
            except (Missing, ValueError):
                continue
            count, last, rest = max((c for c in chains if c[1] is None or c[1][1] < here), key=lambda c: c[0])
            chains.append((count + 1, (n, here), (count, last, rest)))
        _, last, rest = max(chains, key=lambda c: c[0])
        now = {}
        while last:
            now[last[0]] = last[1]
            _, last, rest = rest
        for n in VIEW.keys() - now.keys():
            # Between two that are as far apart as before.
            low, high = max((k for k in now if k < n), default=n), min((k for k in now if k > n), default=n)
            require(low in now and high in now and high - low == now[high] - now[low], f"view method {n}")
            now[n] = now[low] + n - low
        return {n: now[n] for n in VIEW}


def stubs(data):
    """Names of the imports in __TEXT,__stubs, also on a Mac without otool."""
    at = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        kind, length = struct.unpack_from("<II", data, at)
        if kind == 2:  # LC_SYMTAB
            symbols, _, names = struct.unpack_from("<III", data, at + 8)
        elif kind == 0xb:  # LC_DYSYMTAB
            indirect = struct.unpack_from("<I", data, at + 56)[0]
        elif kind == 0x19 and data[at + 8:at + 24].rstrip(b"\0") == b"__TEXT":
            for section in range(at + 72, at + length, 80):
                if data[section:section + 16].rstrip(b"\0") == b"__stubs":
                    start, size = struct.unpack_from("<QQ", data, section + 32)
                    first, stride = struct.unpack_from("<II", data, section + 68)
        at += length
    found = {}
    for i in range(size // stride):
        symbol = struct.unpack_from("<I", data, indirect + 4 * (first + i))[0]
        name = names + struct.unpack_from("<I", data, symbols + 16 * symbol)[0]
        found[data[name:data.index(b"\0", name)].decode()] = start + i * stride - BASE
    return found


# Calls that reach their target through a branch the linker put within their range.
ISLANDS = {0x7c02408: (0x854f410, 0x51b8)}
METHODS = dict(FIRST)  # with those that view.mm replaces


class Part:
    def __init__(self):
        self.names, self.sites, self.slots = set(), set(), {}

    def title(self):
        return " and ".join(sorted(self.names)) or ", ".join(f"{site:#x}" for site in sorted(self.sites))


def parts_of(adapter):
    """What stands or falls together."""
    parts = {}

    def part(name, site):
        for i, members in enumerate(TOGETHER):
            if name in members or site in members:
                key = i
                break
        else:
            key = "needed" if name in NEEDED else (name, site)
        found = parts.setdefault(key, Part())
        if name:
            found.names.add(name)
        return found

    for slot, was, ours in adapter.methods:
        part(ours, slot).slots[slot] = was
    for site in [*CALLS, *TAILS, *INSTEAD]:
        name = adapter.variable.get(site + 4, "touchFirst" if CALLS.get(site) == 0x42e8e5c else None)
        ours = adapter.ours[adapter.label[name]]
        part(ours[0] if ours else None, site if CALLS.get(site) != 0x42e8e5c else "touch").sites.add(site)
    for site in LOOKS:
        part("lookInto", site).sites.add(site)
    part("watchesGui", LISTENS).sites.add(LISTENS)
    for name in sorted(adapter.optional):
        part(name, None)
    return parts


def listening(studio):
    """The words before Studio tells an event of a new listener, behind those of ways, and what leads to them."""
    begin, entry, slot = studio.same(WAYS), studio.same(LISTENS), studio.spare() + 16
    here = begin + 4 * studio.function(WAYS)[3] - 56
    first = studio.word(entry)
    require(studio.word(begin) & 0xffc003ff == 0xd10003ff, WAYS)  # sub sp, sp, #size
    require(first & 0xffc003ff == 0xd10003ff, LISTENS)  # sub sp
    words = [0xf9400010, 0xb4000000 | 11 << 5 | 16, 0xf9400611, 0xb5000000 | 9 << 5 | 17,  # ldr x16, [x0]. cbz x16, out. ldr x17, [x16, #8]. cbnz x17, out
             0xb9401611, 0x34000000 | 7 << 5 | 17, page(here + 24, 17, slot),  # ldr w17, [x16, #20]. cbz w17, out
             0xf9400231 | slot % 4096 // 8 << 10, 0xb4000000 | 4 << 5 | 17,  # ldr x17, [x17, #slot]. cbz x17, out
             0xa9bf7be0, 0xd63f0220, 0xa8c17be0,  # stp x0, x30, [sp, #-16]!. blr x17. ldp x0, x30, [sp], #16
             first, branch(here + 52, entry + 4, False)]
    return here, {begin: RET, entry: branch(entry, here, False), **{here + 4 * i: word for i, word in enumerate(words)}}


def ways(studio):
    """The words before Studio looks for children, and before the calls that READING names."""
    begin = studio.same(WAYS)
    edits = {begin: RET}
    here, end = begin + 4, listening(studio)[0]
    slot = studio.spare()
    children = studio.field(0xd89780, 0x70)
    call, readings = 0xf9400231 | slot % 4096 // 8 << 10, 0xb9400000 | (slot % 4096 + 8) // 4 << 10  # ldr x17, [x17, #call]. ldr w, [x, #readings]
    put = lambda *words: edits.update((here + 4 * i, word) for i, word in enumerate(words))
    for site, (register, far) in LOOKS.items():
        entry = studio.function(site)[1] if site == 0xd8977c else studio.same(site)
        first = studio.word(entry)
        # sub sp, a push or a load from an instance: nothing that counts from its own place.
        if site == 0xd8977c:  # GetChildren starts by copying the very list we checked above.
            require(first >> 5 & 31 == 0 and
                    (first >> 22 == 0x3e5 and shown(first) == [children + 8] or
                     first >> 22 == 0x2a5 and shown(first) == [children, children + 8]), site)
        else:
            require(first & 0xffc003ff == 0xd10003ff or first & 0xffc003e0 == 0xa98003e0 or first >> 22 == 0x3e5, site)
        if far < 3:
            head = [0xb4000000 | 15 << 5 | register, 0xf9400010 | children // 8 << 10 | register << 5,  # cbz x, out. ldr x16, [x, #children]
                    0xb4000000 | 13 << 5 | 16, page(here + 12, 17, slot), 0xf9400a10,  # cbz x16, out. ldr x16, [x16, #16]
                    readings | 17 << 5 | 10, 0xf100061f, 0x7a401940,  # cmp x16, #1. ccmp w10, #0, #0, ne
                    0x54000000 | 7 << 5, call]  # b.eq out
        else:
            head = [0xb4000000 | 9 << 5 | register, page(here + 4, 17, slot), call, 0xb4000000 | 6 << 5 | 17]  # cbz x17, out
        words = [*head, SAVE, 0xaa0003ea | register << 16, 0x52800010 | far << 5, 0xd63f0220, 0xaa0903fe, first]  # mov x10, x. mov w16, #far. blr x17. mov x30, x9
        put(*words, branch(here + 4 * len(words), entry + 4, False))
        edits[entry] = branch(entry, here, False)
        here += 4 * len(words) + 4
    for target in sorted({CALLS[site] for site in READING}):
        put(page(here, 17, slot), readings | 17 << 5 | 17, 0x34000000 | 2 << 5 | 17,  # cbz w17, past the next
            branch(here + 12, studio.place(IMPORT), False), branch(here + 16, studio.same(target), False))
        for site in READING:
            if CALLS[site] == target:
                edits[studio.place(site)] = branch(studio.place(site), here)
        here += 20
    require(here <= end, WAYS)
    return edits


def fit(studio, adapter, part, kept, offsets):
    """The changes for one part, and where everything is that ours use for it."""
    edits, found, fields = {}, {}, {}
    names = set().union(*(adapter.used(name) for name in part.names))
    if part.sites == {0x715ef68} and 0x3a24708 not in studio.entries:
        # Older AudioPlayer:Cancel ends in a tail call. Check the message,
        # wrapper and callee before using the tail entry in studioCall.
        start = studio.unique(0x36000202, 0xa9be4ff4, 0xa9017bfd, 0x910043fd, 0xaa0103f3, 0xaa0003f4)
        message = studio.file.find(b"AudioPlayer:Cancel(actionId)\0", studio.code)
        require(start < studio.code - 72 and message > 0 and
                studio.word(start + 24) == page(start + 24, 0, message) and
                studio.word(start + 28) == 0x91000000 | (message & 4095) << 10 and
                studio.form(start, start + 60) in ("19a4b270f263764f63f6", "aa96e09fb01079915a32"), 0x715ef68)
        tail = start + 60
        goal = goes(studio.word(tail), tail)
        require(studio.word(tail) >> 26 == 5 and 0 < goal < studio.code - 72 and
                studio.form(goal, goal + 72) == "3daaa6cf59a969e7d8e7" and
                struct.unpack_from("<2I", studio.file, tail + 4) == (0x52800000, RET), 0x3a24708)
        return {tail - 4: SAVE, tail: branch(tail, studio.place(IMPORT))}, {0x715ef70: tail + 4, 0x3a24708: goal}
    if part.sites == {0x3824cc} and 0x3824e8 not in studio.entries:
        # Older Blockcast chooses between two signatures. Check both argument
        # lists, the return frames and the size error in this same wrapper.
        start = studio.unique(0x910063e4, 0xaa1603e8, 0x52800040, 0xaa1503e1, 0xaa1403e2, 0xaa1303e3, 0xaa1703e5) - 0x50
        call, tail, cast = start + 0x6c, start + 0xdc, start + 0x108
        require(0 < start < studio.code - 0x148 and
                studio.form(start, tail) in ("589d5d0f8c5f94dc8999", "9727f826519aa267ef1b") and
                studio.word(call) == branch(call, cast) and studio.word(tail) >> 26 == 5 and
                studio.form(cast, cast + 64) == "ee9543035ad2e6469e7b", 0x3824cc)
        other, error = goes(studio.word(tail), tail), studio.same(0x42deba8)
        require(cast < other < studio.code - 68 and studio.form(other, other + 68) == "ab4dc55895c757818455" and
                studio.word(cast - 4) == branch(cast - 4, error), 0x3824e8)
        via = studio.place(VIA[0x3824cc])
        require(studio.word(via - 4) == 0xd10183ff, 0x2ad9934)
        return ({call: branch(call, via), tail - 4: SAVE, tail: branch(tail, via), via: branch(via, studio.place(IMPORT), False)},
                {0x3824d0: call + 4, 0x3824d4: tail + 4, 0x3824e8: cast, 0x3824ec: other, 0x42deba8: error})
    for slot, was in part.slots.items():
        found[slot], (ref, distance) = studio.place(slot), DATA[slot]
        # Its place among the methods of the same class says which one it is, however much is new in it.
        stays = distance and found[slot] == studio.address(ref) + distance
        found[was] = studio.pointer(found[slot]) if stays else studio.same(was)
    for name in sorted(names):
        if name == "scrollText" and 0x53dc34 not in studio.entries:
            # The renderer goes straight from alignment to setting the position.
            # No scrolling step in this Studio, nor any need for its fields.
            a, b = studio.place(0x57590f8), studio.place(0x57591ec)
            store = goes(studio.word(b), b)
            require(b == a + 24 and studio.word(a) == 0x14000002 and
                    studio.word(a + 4) & ~0x1f0000 == 0x1e2039c0 and
                    struct.unpack_from("<4I", studio.file, a + 8) == (0x1e2029ad, 0xaa1603e0, 0x1e204180, 0x1e2041a1) and
                    studio.word(b) >> 26 == 0x25 and 0 <= store < studio.code and
                    struct.unpack_from("<2I", studio.file, store) == (0x2d078400, RET), 0x53dc34)
            continue
        for site in sorted(adapter.sites.get(name, ())):
            if site == 0x537350 and site not in studio.entries:
                # Without the queue predicate, only use the font loader if Studio
                # itself calls it directly with the very same provider.
                at = studio.place(0x546dde0)
                require(studio.word(at) == branch(at, studio.same(0x6ab8c)) and
                        at + 4 == studio.place(0x546dde4) and studio.word(at + 4) == branch(at + 4, studio.same(0x537474)), site)
                continue
            if site not in found:
                found[site] = studio.same(site)
        for at, was in sorted(adapter.offsets.get(name, ((), ()))[0]):
            fields[at, was] = studio.field(at, was)
    if "packScripts" in names:
        # Both allocations index the same size table. One of the two arrays of free lists
        # ends at the head of the list of all objects. Don't assume which one it is.
        width = fields[0x3610aa4, 0xa0]
        objects, rest, head = fields[0x3610aac, 0x78], fields[0x361085c, 0x1f8], fields[0x3610ab8, 0x1b8]
        require(studio.address(0x3610a98) == studio.address(0x3612284) and
                studio.word(studio.place(0x361228c)) == 0xb863594a and
                studio.word(studio.place(0x3610aa4)) & 0xffc003ff == 0x3980011b and
                width > 0 and width % 4 == 0 and head - 2 * width in (objects, rest) and
                abs(objects - rest) >= 2 * width and fields[0x47d3428, 0x20] == studio.field(0x3610858, 0x20) and
                fields[0x3610ae0, 0x40] == studio.field(0x361088c, 0x40), 0x3610aa4)
    touch = []
    for site in sorted(part.sites - LOOKS.keys() - {LISTENS}, key=str):
        if site in INSTEAD:
            if site in RETURNS:
                end, target = RETURNS[site]
                tail, _ = studio.call(end, target, False)
                try:
                    place = studio.place(site)
                except Missing:
                    place = tail - (end - site)
                edits[tail] = RET
            else:
                place = studio.place(site)
            word = studio.word(place)
            expected, first = INSTEAD[site], STARTS.get(site)
            if site == 0x863bfb8:  # All four saves and the frame pointer must move together.
                frame = fields[site - 4, 0xf0]
                delta = frame - 0xf0
                require(64 <= frame <= 512 and frame % 16 == 0 and
                        all(studio.word(place + 4*i) == save + (delta << 12) for i, save in
                            enumerate((0xa90c57f6, 0xa90d4ff4, 0xa90e7bfd), 1)) and
                        studio.word(place + 16) == 0x910383fd + (delta << 10), site)
                expected += delta << 12
                first += delta << 10
            if site == 0x4c98c54:  # Read the same enable byte that the history switch sets.
                first += (fields[0x4c96b8c, 0x159] - 0x159) << 10
            require(word >> 26 == 0x25 if expected is None else word == expected, site)
            if site == 0x70528b0:
                require(studio.word(place - 4) & 0xffc003ff == 0xf9400280 and studio.word(place + 4) == 0xf9400d08, site)
            if site == 0xe008d8:  # The frame is set before Studio chooses the register for the table.
                require(studio.word(place - 4) == 0xa9057bfd and studio.word(place + 4) & ~31 == 0xaa0003e0 and
                        studio.word(place + 8) == 0xaa0803f3, site)
            if site == 0x2f2978c:
                # The last list is in x8. The branch skips the pop and goes to the epilogue.
                require(studio.word(place - 8) == 0xf8bfc10a and studio.word(place - 4) == 0xf240bd40 and
                        studio.word(place + 48) == 0xa9427bfd, site)
        else:
            target = CALLS[site] if site in CALLS else TAILS[site][1]
            place, found[target] = studio.call(site, target, site in CALLS)
        for call, target in BESIDE.get(site, {}).items():
            at = studio.place(call)
            if call == 0x7349c8c and target not in studio.entries:
                # Two identical setters can become separate functions when one field moves.
                # The call inside the otherwise unchanged block still just stores the boolean.
                setter_at = goes(studio.word(at), at)
                require(studio.word(at) >> 26 == 0x25 and 0 <= setter_at < studio.code and
                        studio.word(setter_at) & 0xffc003ff == 0x39000001 and studio.word(setter_at + 4) == RET, call)
            else:
                require(studio.word(at) == branch(at, studio.place(target)), call)
        if CALLS.get(site) == 0x3113bdc:  # Step duration in seconds at options + 8.
            add = studio.word(place - 12)
            options = add >> 10 & 4095
            require(add & 0xffc003ff == 0x910003e4 and options % 8 == 0 and
                    studio.word(place - 84) == 0xfd0003e0 | (options + 8) << 7, site)
        if site == 0x6a30f34:  # Keep the byte count in x27 and pass that length to the string constructor.
            require(studio.word(place + 4) == 0xaa0003fb and studio.word(place + 16) == 0xaa1b03e2, site)
        if CALLS.get(site) == 0x343e4a8:  # Every cache write branches away on a null storage.
            require(studio.word(place + 8) & 0xff00001f == 0xb4000000, site)
        if site == 0x18718d4:  # PlaceBytes on the stack, with the value and error tags at +288 and +336.
            require(studio.word(place - 16) == 0x910203e8 and studio.word(place + 16) == 0x394683e8 and
                    studio.word(studio.place(0x1871b2c)) == 0x394743e8, site)
        if site == 0x3b063b4:  # The sample must release the allocation it first took.
            require(studio.field(0x3aff118, 0x168) == studio.field(0x3b06390, 0x168), site)
        if site in PACK_REPLIES:
            require(studio.word(place - 8) == 0x52800001 | PACK_REPLIES[site] << 5 and studio.word(place - 4) == 0x52800102, site)
        if site == 0x682a4:  # The same callback (152 bytes, align 8) and the two layouts used to report failure.
            require(studio.pointer(studio.place(0xc6cb748)) == studio.same(0x833f0) and
                    studio.word(place - 8) == 0x52801301 and studio.word(place - 4) == 0x52800102 and
                    studio.field(0x83418, 32) == studio.field(0x8bfd0, 32) == 32, site)
        if site == 0x217e38:  # The next call gets how far a part has to be inside from s8.
            require(studio.word(studio.place(0x217e5c) - 4) in (0x4ea81d00, 0x1e204100), site)  # mov v0, v8 or fmov s0, s8
        if site in (0x857c7d4, 0x857cbe0):  # Do not release twice if Studio now balances the allocation.
            require(studio.function(site)[4] == 1000, site)
        if site == 0x49af564:
            require(place + 4 == studio.place(0x49af568), site)
        if site == 0x4645d40 and studio.word(place + 4) == 0xb4000493:
            # An extra CBZ x19 already skips the mark. Start there so the return still lands
            # exactly on the same call. All other instructions must agree.
            _, start, before, now, *_ = studio.function(site)
            require((before, now) == (58, 59) and studio.run(site) == (0x4645d28, start, 7, "same") and
                    studio.run(site + 4) == (site + 4, place + 8, 51, "same") and
                    place + 0x94 == studio.place(0x4645dd0), site)
            place += 4
        elif site in (0x4645d40, 0x7349c78):  # Ours skip a part of these.
            require(studio.function(site)[4] == 1000, site)
        if site == 0x30b6758:  # Need the same pause, frame reset and ring indexing.
            begin, _, count, kind = studio.run(site)
            require(studio.function(0x30a063c)[4] == 1000, site)
            _, writer, _, size, alike, *_ = studio.function(0x309f574)
            if alike != 1000 or kind != "same" or begin > 0x30b6484 or begin + 4 * count <= 0x30b6780:
                # The older writer tests bit zero of the pause byte. Verify the
                # whole writer and pause through resume, including the same globals.
                require(studio.form(writer, writer + 4 * size) == "523c3fc14d797161b0a3" and
                        studio.form(studio.place(0x30b6484), studio.place(0x30b6780) + 4) == "e798efc5e88889cc3386" and
                        studio.address(0x30b64b4) == studio.place(0xd6c2239) == studio.place(0xd6c2238) + 1 and
                        studio.address(0x30b6740) + 8 == studio.place(0xcf13478), site)
        if site in STARTS:
            require(place - 4 == studio.same(site - 4) and studio.word(place - 4) == first, site)
            edits[place - 4] = SAVE
        if site in TAILS:
            before = studio.word(place - 4)
            require((before ^ TAILS[site][0]) & (0xffc003ff if before >> 24 == 0x91 else 0xffffffff) == 0, site)
            edits[place - 4] = SAVE
        via = VIA.get(site, IMPORT)
        edits[place] = branch(place, studio.place(via))
        if via == 0x2ad9938:
            require(studio.word(studio.place(0x2ad9934)) == 0xd10183ff, via)  # see WORDS
            edits[studio.place(via)] = branch(studio.place(via), studio.place(IMPORT), False)
        if site in ASIDE:
            require(studio.word(studio.place(0x2ad9934)) == 0xd10183ff, via)
            way, back, pointer = studio.place(via), place + 4, studio.place(ASIDE[site])
            require(studio.place(via + 36) == way + 36, via)
            edits[place] = branch(place, way, False)
            for word in (page(way, 16, pointer), 0xf9400210 | pointer % 4096 // 8 << 10,  # ldr x16, [x16, #offset]
                         0xeb10001f, 0x540000a1,  # cmp x0, x16. b.ne, past the next four
                         SAVE, page(way + 20, 30, back), 0x910003de | back % 4096 << 10,  # add x30, x30, #offset
                         branch(way + 28, studio.place(IMPORT), False), INSTEAD[site], branch(way + 36, back, False)):
                edits[way] = word
                way += 4
        name = adapter.variable.get(site + 4)
        if name:
            found[site + 4] = place + 4
        if CALLS.get(site) == 0x42e8e5c:
            touch.append(place)
            name = "touchFirst"
        # The lines of studioCall use the registers of the place they come from.
        lines = adapter.after[adapter.label[name]]
        for variable in re.findall(r"_(\w+)@PAGE\b", "\n".join(lines)):
            site_of = {v: k for k, v in adapter.variable.items()}
            if variable in site_of:
                found[site_of[variable]] = studio.same(site_of[variable])
        for n in adapter.takes(site):
            studio.keeps(site, place, n, kept[site, n])
    if part.sites & LOOKS.keys():
        edits.update(ways(studio))
    if LISTENS in part.sites:
        edits.update(listening(studio)[1])
    if touch:
        first, last = studio.place(0x58bcf9c), studio.place(0x58beb30)
        require(first == min(touch) and last == max(touch), "the touch service")
    offsets.update(fields)
    return edits, found


def words(studio):
    """The changes of words alone, by what they are for."""
    for title, changes in WORDS.items():
        def edits():
            for site, was, new in changes:
                if site == 0x3332c8 and (0x3331c8 not in studio.entries or studio.function(site)[3] == 87):
                    # Before the flag, a detached union had no early return.
                    # Use its empty-result arm, with no shared_ptr to release.
                    start = studio.unique(0x3900027f, 0x3901627f, 0xf94017f3, 0xb4000173, 0x91002268, 0x92800009) - 0xc4
                    require(0 < start < studio.code - 87 * 4 and
                            studio.form(start, start + 0x7c) == "3834b9840a6deb6e4d8e" and
                            studio.word(start + 0x7c) == 0x91000280 | studio.field(0x3367b8, 0x2b8) << 10 and
                            studio.form(start + 0x80, start + 87 * 4) == "8de45e97670d7f459e65", site)
                    yield start + 0x64, 0xb4000040  # cbz x0, to mov x21, x0
                    yield start + 0x70, 0xf90017ff  # str xzr, [sp, #40]
                    yield start + 0x74, 0xb4000295  # cbz x21, to the empty result
                    continue
                if site == 0x227ffc and 0x227fe4 not in studio.entries:
                    # The compiler can take the upper bound before the lower one. Identify the whole
                    # nine-word growth function between the same two neighbours. Drop only the cap.
                    _, start, _, size, *_ = studio.function(0x227e0c)
                    at = start + size * 4
                    if studio.word(at + 4) == 0x52880009:
                        require(studio.same(0x227e0c) == start and studio.same(0x228008) == at + 36 and
                                struct.unpack_from("<9I", studio.file, at) == (0xb9400408, 0x52880009, 0x7140111f,
                                0x1a893109, 0x5280020a, 0x7100413f, 0x1a8a8129, 0x0b080121, 0x14000001), site)
                        yield at + 12, 0x2a0803e9  # mov w9, w8
                        continue
                if site == 0x584f04:  # Two adjacent flags. Check their position against the same pointer load.
                    at = studio.place(site)
                    flag = studio.word(at)
                    require(studio.place(site + 8) == at + 8 and
                            flag & 0xffc003ff == 0x91000008 and studio.word(at + 4) == 0x08dffd08 and
                            studio.word(at + 16) & 0xffc003ff == 0xf9400000 and
                            shown(flag)[0] == shown(studio.word(at + 16))[0] + 0x29, site)
                    yield at, flag + (new - was)
                    continue
                if site == 0x30f9bb4 and studio.place(site + 4) == studio.place(site - 4) + 12:
                    # The boolean test can also be LDRB, CMP w8, #1, B.NE to the same block.
                    place = studio.place(site + 4) - 4
                    require(studio.word(place - 8) == 0x39400108 and studio.word(place - 4) == 0x7100051f and
                            studio.word(place) == 0x54000081 and studio.place(site + 16) == place + 16, site)
                    yield place, NOP
                    continue
                place = studio.place(site)
                if isinstance(was, tuple):
                    was = branch(place, studio.place(was[0]), was[1])
                if site in (WAYS, 0x203db28):
                    mask = 0xffc003ff if site == WAYS else 0xffc003e0  # sub sp or push, frame size can change
                    require(place == studio.same(site) and (studio.word(place) ^ was) & mask == 0, site)
                    yield place, RET
                    continue
                if was >> 24 in (0x54, 0xb4) and isinstance(new, int) and new >> 26 == 5:
                    # Take an existing conditional branch unconditionally. Its target
                    # can have moved when the compiler combined loads on the way.
                    word = studio.word(place)
                    require((was ^ word) & 0xff00001f == 0, site)
                    target = place + 4 * (word >> 5 & 0x7ffff)
                    end = site + 4 * (was >> 5 & 0x7ffff)
                    if site == 0x790ebb8:  # After three scalar or vector moves we test the same pointer.
                        require(studio.place(end + 12) == target + 12 and studio.word(target + 12) == 0xb4000074, site)
                    else:
                        require(studio.place(end) == target, site)
                    yield place, branch(place, target, False)
                    continue
                require(studio.word(place) == was, site)
                yield place, branch(place, studio.place(new[0]), new[1]) if isinstance(new, tuple) else new
        yield title, edits

    def analysis():
        # A model change queues work on Studio's analysis thread. Ask for its full invalidation before
        # the next check, as the five-minute timer does. The incremental path keeps the old model's
        # types in the global arenas.
        place, timer = studio.place(0x6640200), studio.place(0x6640224)
        table, callbacks = studio.word(place), studio.address(0x6640200 - 4)
        require(table & ~(4095 << 10) == 0x91000129 and callbacks % 4096 >= 32, 0x6640200)
        require(studio.pointer(callbacks - 32) == studio.place(0x664c7e4) and
                studio.pointer(callbacks) == studio.place(0x664c82c) and studio.word(timer) == 0x52800021, 0x6640200)
        yield place, table - (32 << 10)  # same service, timer's callback table
        yield timer, 0x52800001  # cancel instead of rearming the timer
    yield "the types of a changed model stay", analysis

    def controller():
        # The step still reaches a controller that a listener before it took out of the place, where it
        # finds no UserInputService. Loading the flag with one word less leaves room to return then.
        place = studio.place(0x59796f4)
        flag = studio.address(0x59796f8)
        require([studio.word(place + 4 * n) for n in (0, 3, 21)] == [0xaa0003f4, 0x39400108, 0xa9417bfd], 0x59796f4)
        yield place + 4, 0xb4000280  # cbz x0, to the return
        yield place + 8, page(place + 8, 8, flag)
        yield place + 12, 0x39400108 | flag % 4096 << 10  # ldrb w8, [x8, #offset]
    yield "a controller without a place ends Studio", controller


def places(adapter):
    """Every place in Studio's own code that all of this names."""
    sites = {0x6640200, 0x6640224, 0x664c7e4, 0x664c82c, 0x59796f4, *VIA.values(), *VIEW.values(), *CALLS, *CALLS.values(), *TAILS, *INSTEAD, *LOOKS, LISTENS}
    # Independent callers and callees identify a function even after most of its body changes.
    sites |= {0x91f9c, 0x4d852c8, 0x71327ec, 0x27e0de8,  # removing an entry from the signal table
              0x36003d0, 0x47584ec, 0x47d8034, 0x47d6584,  # lua_gc
              0x360a080, 0x360a2e8, 0x360cb80, 0x361fa38,  # luaD_reallocstack
              0x35a6574, 0x35fea08, 0x484ece0, 0x3600b6c,  # lua_getinfo
              0x35af034, 0x68a75dc, 0x68a7c98,  # loading bytecode
              0x36cf3c, 0x36c07c, 0x5384344, 0x538363c,  # a mesh's collision data
              0x7c444, 0x476b9a8, 0x46c95dc, 0x46c7748,  # stepping and pausing scripts
              0x4d10a20, 0x4b73ec0, 0x2f15b84, 0x1d1faf0, 0x1b30fbc,  # publishing and closing
              0x42dcfd4, 0xda5b30, 0x5870, 0x6f60, 0x1592c,  # air, headset, network rates, clone watcher
              0xd92ed8, 0x181e444, 0x59c60a4,  # counting a model
              0x5230104, 0x5b47b10,  # other references to method tables
              0x227e0c, 0x228008, 0x63ef088, 0x4f4092c, 0x288d308, 0x63e21d4,
              0x2a6e534, 0x2986850, 0x2986860}  # neighbours of small or repeated functions
    sites |= {t for _, t in TAILS.values()} | {ref for ref, _ in DATA.values()} | {t for _, t in ISLANDS.values()} | set(METHODS.values())
    sites |= {call for calls in BESIDE.values() for pair in calls.items() for call in pair}
    sites |= {site for changes in WORDS.values() for site, _, _ in changes}
    sites |= {goal[0] for changes in WORDS.values() for change in changes for goal in change if isinstance(goal, tuple)}
    sites |= {site - 4 for site in STARTS}
    sites |= {place for pair in RETURNS.values() for place in pair}
    sites |= {also for more in ALSO.values() for also in more}
    for name in adapter.sites:
        sites |= adapter.sites[name] | {at for at, _ in adapter.offsets[name][0]}
    sites |= set(adapter.variable)
    return sites - {*STUBS, *TEXTS, *DATA, *ISLANDS}


def write(path, finder, table, adapter):
    """The functions that all of this names, and where they show the offsets that ours use."""
    file = Path(path).read_bytes()
    word = lambda place: struct.unpack_from("<I", file, place)[0]
    if word(0x2a6d92c) != branch(0x2a6d92c, 0x8597444):
        sys.exit("The addresses are those of Studio 0.751.0.7511598")
    sites = places(adapter)
    methods = Studio.methods(SimpleNamespace(file=file, code=min(stubs(file).values()), pointer=lambda place: struct.unpack_from("<Q", file, place)[0] - BASE), VIEW[44])
    require([methods[n] for n in VIEW] == list(VIEW.values()), "the view's methods")
    sites |= set(methods)
    lines = subprocess.check_output([finder, "--write", path, *(f"{site:x}" for site in sorted(sites))], text=True).splitlines()
    lines += [f"method view {n:x} {was:x}" for n, was in enumerate(methods)]
    for site in sorted([*CALLS, *TAILS, *INSTEAD]):
        lines += [f"keep {site:x} {n} {setter(word, site, n):x}" for n in adapter.takes(site)]
    for name in sorted(adapter.sites):
        told, bare = adapter.offsets[name]
        if bare:
            sys.exit(f"{name} has {bare[0]} without the place that shows it: write at(place, number)")
        for at, was in sorted(told):
            for at in (at, *ALSO.get(at, ())):
                if was not in shown(word(at), at):
                    sys.exit(f"{at:#x} does not show {was:#x}, for {name}")
    table.write_bytes(("\n".join(lines) + "\n").encode())
    print(f"{sum(line.startswith('function') for line in lines)} functions", file=sys.stderr)


def code_of(data):
    """Where __TEXT,__text starts and ends."""
    at = 32
    for _ in range(struct.unpack_from("<I", data, 16)[0]):
        kind, length = struct.unpack_from("<II", data, at)
        if kind == 0x19:
            for section in range(at + 72, at + length, 80):
                if data[section:section + 7] == b"__text\0":
                    start, size = struct.unpack_from("<QQ", data, section + 32)
                    return start - BASE, start - BASE + size
        at += length


def list_words(studio, copy, out):
    """For each instruction that the copy has changed, its address as linked (u64) and Roblox's word (u32)."""
    was, now = (Path(path).read_bytes() for path in (studio, copy))
    start, end = code_of(was)
    if code_of(now) != (start, end):
        sys.exit("The copy has its code elsewhere")
    with open(out, "wb") as file:
        for at in range(start, end, 4096):
            stop = min(at + 4096, end)
            if was[at:stop] != now[at:stop]:
                for place in range(at, stop, 4):
                    if was[place:place + 4] != now[place:place + 4]:
                        file.write(struct.pack("<Q", BASE + place) + was[place:place + 4])


def main():
    here = Path(__file__).parent
    mode = sys.argv[1] if sys.argv[1].startswith("--") else None
    if mode == "--words":
        return list_words(*sys.argv[2:])
    table = here / "layout.txt"
    if mode == "--package":
        adapter = Adapter.__new__(Adapter)
        adapter.__dict__ = marshal.loads((here / "view.dat").read_bytes())
    else:
        adapter = Adapter((here / "view.mm").read_text(encoding="utf-8"))
        if mode == "--index":
            Path(sys.argv[2]).write_bytes(marshal.dumps(vars(adapter)))
            return
    path, finder = sys.argv[2 if mode else 1:]
    METHODS.update((slot, was) for slot, was, _ in adapter.methods)
    if mode == "--write":
        return write(path, finder, table, adapter)
    methods, kept, calls = {}, {}, {}
    new = places(adapter)
    for line in table.read_text().splitlines():
        kind, name, was, *sites = line.split()
        if kind == "function":
            new -= set(range(int(name, 16), int(name, 16) + 4 * int(was, 16), 4))
        elif kind == "keep":
            kept[int(name, 16), int(was)] = int(sites[0], 16)
        elif kind == "method":
            methods[int(was, 16)] = int(sites[0], 16)
        elif kind == "call":
            pair = int(was, 16), int(name, 16)
            calls[pair] = None if pair in calls else pair[0] + 4 * int(sites[0], 16)
    if new:
        # A fault of ours, whatever Studio it is.
        sys.exit(f"layout.txt does not have {', '.join(map(hex, sorted(new)))}: run layout.py --write")
    studio = Studio(path, finder, table, calls)
    edits, found, offsets, lacks, out = {}, {}, {}, set(), []
    parts = parts_of(adapter)
    try:
        view = studio.view(methods)
        new = fit(studio, adapter, parts.pop("needed"), kept, offsets)
    except Missing as what:
        print(f"The view does not fit ({what})", file=sys.stderr)
        # Renewal and the name of a test's end signal are independent of the renderer.
        view = {}
        parts = {k: p for k, p in parts.items() if p.names & {"startRequest", "named"}}
    else:
        edits.update(new[0])
        found.update(new[1])
    for title, changes in words(studio):
        if not view and title not in SIGN_IN:
            continue
        try:
            edits.update(list(changes()))
        except Missing as what:
            out.append(f"{title} ({what})")
    for part in parts.values():
        try:
            new = fit(studio, adapter, part, kept, offsets)
            edits.update(new[0])
            found.update(new[1])
        except Missing as what:
            out.append(f"{part.title()} ({what})")
            lacks |= part.names
    if out:
        print("Left out, as this Studio differs there: " + ", ".join(dict.fromkeys(out)), file=sys.stderr)
    status = 20 if not view else 21 if out else 0
    if mode not in ("--prepare", "--package"):
        sys.exit(status)

    # Compress equal shifts for the few ranges that view.mm refers to.
    moves = []
    for site in sorted(set(adapter.variable).union(*adapter.sites.values(), METHODS, METHODS.values())):
        shift = found[site] - site if site in found else None
        if moves and moves[-1][2] == shift:
            moves[-1][1] = site
        else:
            moves.append([site, site, shift])
    # The published settings alone outgrew Studio's 1.5 MiB shared segment.
    # Match the complete segment descriptor (string view and capacity).
    name = studio.file.find(b"BackendConfig\0", studio.code)
    if name >= 0:
        segment = studio.file.find(struct.pack("<QQQ", BASE + name, 13, 0x180000), studio.code)
        if segment >= 0:
            edits[segment + 16] = 4 << 20
    with open(path, "r+b") as engine:
        for place, word in edits.items():
            engine.seek(place)
            engine.write(struct.pack("<I", word))
    if mode == "--package":
        for lo, hi, by in moves:
            print("move", lo, hi, -1 if by is None else by)
        for was, now in sorted(view.items()):
            print("slot", was, now)
        for (site, was), now in sorted(offsets.items()):
            if now != was:
                print("field", site, now)
        for name in sorted(lacks):
            print("missing", name)
        print("end")
        sys.exit(status)
    print("-DRENIUM_LAYOUT=" + ",".join(f"{{{lo},{hi},{'NOWHERE' if d is None else d}}}" for lo, hi, d in moves))
    print("-DRENIUM_VIEW=" + ",".join(f"{{{was},{now}}}" for was, now in sorted(view.items())))
    print("-DRENIUM_FIELDS={0,0}" + "".join(f",{{{at},{now}}}" for (at, was), now in sorted(offsets.items()) if now != was))
    print('-DRENIUM_LACKS=""' + "".join(f',"{name}"' for name in sorted(lacks)))
    sys.exit(status)


main()
