//! The two images checked in full. An address in 7511605 also names the same site
//! in a new Studio, where the preparer finds it from the table written here.
pub fn moved(sha: &str) -> Option<bool> {
    match sha {
        "a3eb6e3d9e2db8c3136f3abb32df383667e0e24c433f9ec2839e24c1ab56e0e9" => Some(false),
        "ab41e558396aa81949342674b40ff0970e3e7efca62d81a6890bb3eea87c4c42" => Some(true),
        _ => None,
    }
}

pub fn rva(rva: usize, moved: bool) -> usize {
    if !moved {
        return rva;
    }
    // Only these sites were compared with 7511608. Even neighbouring
    // functions can move by different amounts.
    let by = match rva {
        0x830ce0 | 0xa57010 | 0xd27e48 | 0xf19a40 | 0xf2f830 => 0xa0,
        0x4d40350 | 0x4d41eb0 | 0x6524a70 | 0x6524c9e | 0x652eec0 => 0xf0,
        0x6593bf0 | 0x6593ef0 | 0x65a17c0 => 0xf0,
        0x818bc0 | 0x8277d0 | 0xa7c410 | 0xa7c420 | 0xb14cbb | 0xb15130 | 0xb163bc | 0xb163e5
        | 0xb16450 | 0xb1647c | 0xb27430 | 0xb279a0 | 0xb2d5c0 | 0xb2db20 | 0xb36430 | 0xc07bf0
        | 0xc123b0 | 0xc15e60 | 0xc16380 | 0xc2693d | 0xc26973 | 0xc38890 | 0xd212bd | 0xd27fb6
        | 0xd380b0 | 0xd38136 | 0xd67f60 | 0x170a79e | 0x170fa90 | 0x17180cb | 0x1719766
        | 0x1adf7f0 | 0x1ae07d0 | 0x1ae10b0 | 0x1ae1a50 | 0x2216d70 | 0x2325e50 | 0x28246b0
        | 0x2d004f0 | 0x2d010c0 | 0x2d01de0 | 0x33e5b70 | 0x33e5c10 | 0x33e6650 | 0x3415c30
        | 0x341d9a0 | 0x341d9d0 | 0x3421da0 | 0x3422830 | 0x344f230 | 0x3494ad0 | 0x3495062
        | 0x349fa20 | 0x34a02e9 | 0x34a0fa7 | 0x34a377b | 0x3acb2f0 => 0xa0,
        0x3fad520 | 0x3fcf400 => 0xf0,
        0x3ad4a90 | 0x3addd00 | 0x3addda0 | 0x3addf40 | 0x3ade0c0 | 0x3ade4f0 | 0x3ffbb93
        | 0x404d2ac | 0x406d2e2 | 0x4070ed0 | 0x4070f60 | 0x4071a00 | 0x4075ba8 | 0x4075c45
        | 0x4075c98 | 0x4137625 | 0x4137646 | 0x413774e | 0x4137755 | 0x4138e00 | 0x41593fe
        | 0x415941f | 0x42b4660 | 0x42c2290 | 0x42c2ee0 | 0x42f2690 | 0x4581b49 | 0x45b89a0
        | 0x45b8a32 | 0x45b9a7c | 0x462a500 | 0x462bbb0 | 0x462be80 | 0x4630b93 | 0x4631283
        | 0x463259a | 0x4632b2e | 0x45f1f30 | 0x48d8290 | 0x51259cc | 0x5129660 | 0x5170af0
        | 0x5171610 | 0x5185b10 | 0x51d7479 | 0x54b613b | 0x56757d4 | 0x5cf9d80 | 0x5d52430
        | 0x5dd94f0 | 0x652671e | 0x65269b3 | 0x6605bb0 | 0x6605dd0 | 0x6619ce0 => 0xf0,
        0x465ff30 | 0x4663150 | 0x4663520 | 0x46650d0 | 0x46c8f30 | 0x46c9310 | 0x46ca180 => 0x100,
        0x475b660 | 0x475b9d0 => 0x1b0,
        0x661d3e0 | 0x6637220 | 0x6638740 | 0x664afc0 => 0x6e0,
        0x664f7b0 => 0x960,
        0x6cab50f | 0x6cab670 | 0x6df73d9 | 0x6e10587 | 0x6e10c44 | 0x6e4774a | 0x73011e0
        | 0x730167c | 0x730f3c0 | 0x730f884 | 0x731e400 | 0x731e5e0 | 0x7423440 | 0x86cb8c0
        | 0x8b53650 | 0x8b53691 | 0x8b57419 | 0x8b5743f => 0x980,
        0x9e7b810 | 0x9e82890 | 0xa094258 | 0xe008000 | 0xe02e518 | 0xefd6000 => 0,
        0xa3cfd70 | 0xa3cfe00 | 0xa3cffa0 => 0x40,
        // The parts of a style rule.
        0xd7fde4 => 0xa0,
        // What touches a part that a script watches.
        0xa77930 => 0xa0,
        0x516fa10 | 0x51737a0 => 0xf0,
        // Where the binding takes its first body, and that body's part.
        0x516fa5c => 0xf0,
        0xcbe690 => 0xa0,
        // Instance casts during parenting and the primary vtables they see.
        0x5176460 | 0x51e67a0 => 0xf0,
        0x9e99c70 | 0x9e9e220 | 0x9e9fc90 | 0x9ea38c0 | 0x9ea4520 => 0,
        0xa5e2d60 | 0xa673298 => 0x140,
        // Elapsed time in the allocation and deallocation counters.
        0x42e6143 | 0x42e61e4 => 0xf0,
        // The job of a `SweepPartAsync`, and what tells its caller of an error.
        0x9478800 => 0x9d0,
        0x4931e30 => 0xf0,
        // Where a part is by the joints that move it, and what limits such a joint.
        0x5f22570 | 0x610b1e4 | 0x610b1f7 => 0xf0,
        // The history of changes, and what plays a step of it.
        0x4c10ddd | 0x4c10e0d | 0x4c15c54 | 0x4c15d11 | 0x4c15d69 | 0x4c18580 | 0x4c1ab0d
        | 0x4c1ab66 => 0xf0,
        0x827b90 | 0xbb0280 | 0xbc0640 | 0xc62780 | 0xc87e70 => 0xa0,
        // The open places and the one in front, a listener's news and number, and a solid's faces.
        0x1ae1a85 | 0x1ae1a89 | 0x2d01114 | 0x2d01131 => 0xa0,
        0x40b6f20 => 0xf0,
        // The piece that a union made anew takes, and the grid for its precise shape.
        0x40b8560 | 0x410a520 | 0x417bcd0 | 0x49071c8 | 0x4929530 | 0x49297c0 | 0x492a640
        | 0x492ae97 | 0x492aea6 | 0x59747c0 => 0xf0,
        // What a panel of a plugin begins with, and the steps of `StepPhysics`.
        0x48ca7c0 | 0x51793e0 => 0xf0,
        // Where a step finds that its world is in no place.
        0xc160a0 | 0xc160cf => 0xa0,
        // What is told of the end of a method that a script waits for, that script's sleep, and where
        // its errors end.
        0x463cf00 | 0x463d3d0 => 0xf0,
        0x3acc780 => 0xa0,
        // The table of Studio's stream over given bytes.
        0x9e3e790 => 0,
        // The end of the task that sets up a view.
        0xa0f5800 => 0,
        // A file is counted, asked for and answered, and a view asks whether none is on its way.
        0x9467b0 | 0x9581d1 | 0x95834d => 0xa0,
        0x536b91a => 0xf0,
        // The objects in one of a file that is text.
        0x4b4d790 | 0x4b4d89b | 0x4b4e130 => 0xf0,
        // The properties of a UIDragDetector, and how its drag ends.
        0x7301a50 | 0x7304e50 => 0x980,
        // A SharedTable that goes, and the selectors in brackets.
        0x437ab40 | 0x4937730 => 0xf0,
        // Terrain rows and numeric columns in binary places.
        0x4a6f3ed | 0x4a709e0 | 0x4b1e100 | 0x4b1e510 | 0x4b1e840 | 0x4b25740 => 0xf0,
        // Images, materials and what gets them.
        0x812700 | 0x856410 | 0x2102d20 => 0xa0,
        0x54be1a0 | 0x54bf720 | 0x54c0e5b | 0x54c64bd | 0x54c8970 | 0x5676070 | 0x5676190
        | 0x567bc10 => 0xf0,
        0x54711cb | 0x5475e6f | 0x5545c9d | 0x554650c => 0xf0,
        // Whether light is due.
        0x54a5040 | 0x566ad70 => 0xf0,
        0xa61c4c8 | 0xa63d498 => 0x140,
        0xe04a590 | 0xe05f3a0 => 0x20,
        // A child that comes while scripts work in parallel.
        0x3494f7f => 0xa0,
        // The uploads of new unions before a save.
        0x883340 | 0xc72bb0 | 0x1caa5f0 => 0xa0,
        0x42e14c0 | 0x5221407 | 0x52215af => 0xf0,
        // The place of an open script.
        0x8501b30 => 0x980,
        // The open tab of a script, a new one, whether two are the same one, and one let go.
        0x86c4080 | 0x86c46c0 | 0x8811ce0 | 0x86c7c40 | 0x84f7490 => 0x980,
        0x2813390 => 0xa0,
        // The tool bar beside the tabs goes.
        0x7f5b864 => 0x980,
        // `ScriptDebuggerService:Pause`: the function and its call.
        0x46ff630 | 0x4668acb => 0x100,
        // What its server tells Studio's side: the calls and the function.
        0x4691e6d | 0x4691fc6 | 0x46ab184 | 0x46b1f9d | 0x46b4b45 => 0x100,
        0x942bcd0 => 0x9d0,
        // The list of copied scripts: its end, a new DataModel for it, a copy, and one gone.
        0x2824020 | 0x2824160 | 0x2823b40 | 0x2823970 => 0xa0,
        // The open place went to another one on Roblox.
        0x1577320 => 0xa0,
        // The mesh of a union that Roblox keeps.
        0x973660 => 0xa0,
        // The textures of a character are done.
        0x5fdad90 => 0xf0,
        // What a gamepad selects next, the page with it, and whether a modal button shows.
        0x59d8500 | 0x59dbce0 | 0x59e2340 | 0x651c990 | 0x6606edb | 0x65531f0 => 0xf0,
        // A Humanoid that comes into a world: its calls, the list, that world's settings and its own list.
        0x5cf7d72 | 0x5cf7d69 | 0x5cf7d79 | 0x5cf7e6a | 0x5fbc540 => 0xf0,
        0xa781c0 | 0xa80c30 | 0x33db3b0 => 0xa0,
        // `lua_mainthread`.
        0x3ac6ff0 => 0xa0,
        // What moves a rig: `IKMoveTo`, and the IKControls of a step.
        0xc0eb40 => 0xa0,
        0x5fbb490 => 0xf0,
        // StudioCrashDetails and the start of aboutToQuit.
        0x8899710 | 0x75cd4a0 => 0x980,
        0x8200fc => 0xa0,
        _ => unreachable!("unchecked Studio location {rva:#x}"),
    };
    rva + by
}
