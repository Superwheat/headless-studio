//! Extra sites used by the backend, grouped by the fix that needs them.
//! Most of the old addresses already have a rule of their own in the manifest.
//! These are the remaining groups. Only the table writer uses an old address
//! to locate code. At run time it is just the name of the site.
use super::*;
use known::Place;

#[path = "../../../renium-backend/src/fixed/addresses.rs"]
mod addresses;

enum Need {
    Hook(u32),
    Call(u32),
    Address(u32),
    Exact(u32),
    Field(u32, u32),
    Same(u32, u32),
}
use Need::*;

impl Need {
    fn site(&self) -> u32 {
        match *self {
            Hook(s) | Call(s) | Address(s) | Exact(s) | Field(s, _) | Same(s, _) => s,
        }
    }

    fn fits(&self, image: &Image, place: &Place) -> bool {
        match *self {
            Hook(_) => place.start >= 14,
            Call(_) => image
                .one(place.at)
                .is_ok_and(|i| i.is_call_near() && i.len() == 5),
            Address(_) => true,
            Exact(_) => place.exact,
            Field(_, was) => place.fields.contains_key(&was),
            Same(_, was) => place.fields.get(&was) == Some(&was),
        }
    }
}

const GROUPS: &[(&str, &[Need])] = &[
    (
        "solid_faces",
        &[
            Hook(0x40b8560),
            Address(0xc62780),
            Field(0x40b8560, 0x60),
            Field(0x40b6f20, 0x150),
        ],
    ),
    (
        "union_mesh",
        &[
            Hook(0x492a640),
            Hook(0x4929530),
            Hook(0x49297c0),
            Call(0x492ae97),
            Call(0x492aea6),
            Address(0xbc0640),
            Address(0xc87e70),
            Address(0x417bcd0),
            Address(0x59747c0),
            // Studio ends the ten vectors of our copy of the mesh.
            Exact(0xbb0280),
            Same(0x4929530, 8),
            Same(0x4929530, 0x10),
            Same(0x492a640, 0x18),
            Same(0x492a640, 0x1c0),
            Same(0x492a640, 0x1c2),
        ],
    ),
    (
        "script_tabs",
        &[
            Hook(0x86c4080),
            Hook(0x86c46c0),
            Address(0x8811ce0),
            Address(0x2813390),
            Field(0x86c46c0, 0x128),
            Same(0x86c7c40, 0x28),
            Same(0x84f7490, 0x98),
            Same(0x8811ce0, 0x50),
        ],
    ),
    ("script_place", &[Address(0x8501b30)]),
    ("toolbar", &[Call(0x7f5b864)]),
    (
        "nested_objects",
        &[Hook(0x4b4e130), Call(0x4b4d89b), Address(0x4b4d790)],
    ),
    (
        "open_team",
        &[
            Hook(0x1ae07d0),
            Hook(0x1ae10b0),
            Hook(0x1ae1a50),
            Address(0x1adf7f0),
            Same(0x1ae1a85, 0x38),
            Same(0x1ae1a89, 0x28),
        ],
    ),
    (
        "listener",
        &[
            Hook(0x2d01de0),
            Hook(0x2d010c0),
            Hook(0x2d004f0),
            Same(0x2d01131, 8),
            Same(0x2d01114, 0x10),
            Same(0x2d004f0, 0x18),
        ],
    ),
    ("panel_side", &[Hook(0x48ca7c0)]),
    ("air", &[Hook(0x2216d70), Field(0x2216d70, 0x3d0)]),
    (
        "bound_parts",
        &[
            Hook(0x51737a0),
            Hook(0x516fa10),
            Address(0xa77930),
            Field(0x516fa10, 0x1490),
            Field(0x516fa10, 0x450),
            Same(0x516fa5c, 8),
            Same(0xcbe690, 0x220),
        ],
    ),
    (
        "joints",
        &[
            Call(0xb14cbb),
            Call(0xb163bc),
            Call(0xb16450),
            Call(0xb163e5),
            Call(0xb1647c),
            Address(0xb15130),
            Address(0xa7c410),
            Address(0xa7c420),
        ],
    ),
    ("pause", &[Call(0x4668acb), Address(0x46ff630)]),
    (
        "debugger_connection",
        &[Call(0x4691e6d), Call(0x4691fc6), Address(0x942bcd0)],
    ),
    (
        "method_error",
        &[
            Hook(0x463d3d0),
            Hook(0x463cf00),
            Hook(0x3acc780),
            Same(0x463cf00, 0x40),
            Same(0x463d3d0, 0x28),
        ],
    ),
    (
        "character_textures",
        &[Hook(0x5fdad90), Field(0x5fdad90, 0xcc8)],
    ),
    ("published_mesh", &[Hook(0x973660)]),
    (
        "copied_scripts",
        &[
            Hook(0x2824020),
            Hook(0x2824160),
            Hook(0x2823b40),
            Hook(0x2823970),
        ],
    ),
    ("published_place", &[Hook(0x1577320)]),
    ("path_link", &[Hook(0x170fa90), Field(0x170fa90, 0xf0)]),
    ("ik_move", &[Hook(0xc0eb40)]),
    ("ik_controls", &[Hook(0x5fbb490)]),
    ("queue_text", &[Hook(0x652eec0)]),
    (
        "measure_text",
        &[Hook(0x6593bf0), Hook(0x6593ef0), Hook(0x65a17c0)],
    ),
    ("network_rate", &[Hook(0x4d40350), Hook(0x4d41eb0)]),
    (
        "crash_details",
        &[Hook(0x8899710), Call(0x8200fc), Address(0x75cd4a0)],
    ),
    (
        "humanoid",
        &[
            Call(0x5cf7d69),
            Call(0x5cf7d79),
            Call(0x5cf7e6a),
            Address(0x5fbc540),
            Address(0xa781c0),
            Address(0xa80c30),
            Address(0x33db3b0),
            Field(0x5cf7d72, 0x8c0),
        ],
    ),
    (
        "sounds",
        &[
            Hook(0x9467b0),
            Call(0x9581d1),
            Call(0x95834d),
            Call(0x536b91a),
            Same(0x9467b0, 0x58),
            Same(0x9467b0, 0x1c8),
        ],
    ),
    (
        "selection",
        &[
            Hook(0x59e2340),
            Hook(0x59dbce0),
            Hook(0x651c990),
            Hook(0x59d8500),
            Hook(0x65531f0),
        ],
    ),
    ("page_jump", &[Call(0x6606edb)]),
    ("step_end", &[Address(0xc160a0), Address(0xc160cf)]),
    ("view_task", &[Address(0xa0f5800)]),
    ("main_thread", &[Field(0x3ac6ff0, 0x28)]),
];

pub fn missing(places: &BTreeMap<u32, Place>) -> impl Iterator<Item = String> + '_ {
    GROUPS
        .iter()
        .filter(|(_, needs)| needs.iter().any(|need| !places.contains_key(&need.site())))
        .map(|(name, _)| format!("render.fixed.{name}"))
}

pub fn sites() -> impl Iterator<Item = u32> {
    GROUPS
        .iter()
        .flat_map(|(_, needs)| needs.iter().map(Need::site))
}

impl Image<'_> {
    pub fn reference_sites(&self, bytes: &[u8], rules: &Rules) -> Result<Value> {
        let digest = <sha2::Sha256 as sha2::Digest>::digest(bytes);
        let moved = addresses::moved(&format!("{digest:x}"));
        let mut values = serde_json::Map::new();
        let other = moved.is_none().then(|| self.fixed(rules));
        for site in sites() {
            let at = match moved {
                Some(moved) => addresses::rva(site as usize, moved) as u32,
                None => {
                    other
                        .as_ref()
                        .unwrap()
                        .get(&site)
                        .with_context(|| format!("missing fix {site:x}"))?
                        .at
                }
            };
            values.insert(format!("{site:x}"), at.into());
        }
        Ok(Value::Object(values))
    }

    // The thread's list is copied and its first word incremented when the engine
    // starts a thread. Ending one decrements that same word.
    fn script_list(&self, main: u32, luau: &Luau) -> Option<u32> {
        let [global, thread, end] = self.pieces(main).ok()?[..] else {
            return None;
        };
        if global.code() != Code::Mov_r64_rm64
            || global.memory_base() != Register::RCX
            || global.memory_displacement32() != luau.global_offset
            || thread.code() != Code::Mov_r64_rm64
            || thread.memory_base() != global.op0_register()
            || thread.op0_register() != Register::RAX
            || end.mnemonic() != Mnemonic::Ret
        {
            return None;
        }
        let [told, ..] = luau.leaving?;
        let mut copied = Vec::new();
        let mut ended = Vec::new();
        for call in self.calls(told).ok()? {
            for w in self.whole(call).ok()?.windows(5) {
                let (load, count) = (&w[0], &w[4]);
                if !count.has_lock_prefix()
                    || count.memory_displacement32() != 0
                    || load.code() != Code::Mov_r64_rm64
                    || load.op1_kind() != OpKind::Memory
                    || load.op0_register() != count.memory_base()
                {
                    continue;
                }
                let at = load.memory_displacement32();
                match count.code() {
                    Code::Inc_rm32
                        if w[1].code() == Code::Mov_rm64_r64
                            && w[1].memory_displacement32() == at
                            && w[1].op1_register() == load.op0_register() =>
                    {
                        copied.push(at)
                    }
                    Code::Xadd_rm32_r32 => ended.push(at),
                    _ => {}
                }
            }
        }
        copied.retain(|n| ended.contains(n));
        let [field] = copied[..] else { return None };
        Some(field)
    }

    fn view_task(&self, slot: u32) -> Option<()> {
        let [views, jump] = self.pieces(self.pointer(slot)?).ok()?[..] else {
            return None;
        };
        let reads = |i: Instruction, field| {
            i.code() == Code::Mov_r64_rm64
                && i.op0_register() == Register::RCX
                && i.memory_base() == Register::RCX
                && i.memory_displacement32() == field
        };
        (reads(views, 0x38) && jump.is_jmp_short_or_near()).then_some(())?;
        let view = self.one(jump.near_branch_target() as u32).ok()?;
        reads(view, 0x80).then_some(())
    }

    // No unwind entry for this leaf. It copies 16 then 8 bytes of
    // DockWidgetPluginGuiInfo and passes its second member on.
    fn panel(&self) -> Option<Place> {
        let copy = b"\x0f\x10\x02\x48\x8b\xc1\xf2\x0f\x10\x4a\x10";
        let mut found = None;
        for &(from, to) in &self.text {
            let code = self.pe.derva_slice::<u8>(from, (to - from) as usize).ok()?;
            for off in memchr::memmem::find_iter(code, copy) {
                let at = from + off as u32;
                let [_, _, _, a, b, _, member, jump] = self.pieces(at).ok()?[..] else {
                    continue;
                };
                let start = a.memory_displacement32();
                if a.code() == Code::Movups_xmmm128_xmm
                    && a.memory_base() == Register::RCX
                    && b.code() == Code::Movsd_xmmm64_xmm
                    && b.memory_base() == Register::RCX
                    && b.memory_displacement32() == start + 16
                    && member.memory_displacement32() == start + 4
                    && jump.is_jmp_short_or_near()
                {
                    if found.is_some() {
                        return None;
                    }
                    found = Some(Place {
                        at,
                        start: prologue(self, at).ok()?.into(),
                        ..Place::default()
                    });
                }
            }
        }
        found
    }

    // Labels and buttons can have nearly identical implementations.
    // The board rule found the virtual method of each independently,
    // along with its first call (measuring the same layout).
    fn text_measure(&self, board: &[u32; 21], index: usize, kind: &str) -> Option<Place> {
        let name = self.text(&format!(".?AV{kind}@RBX@@")).ok()?;
        let tables = self.vftables(name - 16).ok()?;
        let &(_, table) = tables.iter().find(|t| t.0 == board[14 + index])?;
        let at = self.method(table, 1).ok()?;
        let code = self.whole(at).ok()?;
        let call = code.iter().position(Instruction::is_call_near)?;
        let saved = |reg| {
            code[..call]
                .iter()
                .any(|i| i.mnemonic() == Mnemonic::Mov && i.op1_register() == reg)
        };
        if code[call].ip32() != board[index]
            || ![Register::RDX, Register::R8, Register::R9]
                .into_iter()
                .all(saved)
        {
            return None;
        }
        Some(Place {
            at,
            start: prologue(self, at).ok()?.into(),
            ..Place::default()
        })
    }

    fn extra_sites(&self) -> BTreeMap<u32, Place> {
        let mut found = self.find_sites();
        if let std::collections::btree_map::Entry::Vacant(p) = found.entry(0x48ca7c0)
            && let Some(panel) = self.panel()
        {
            p.insert(panel);
        }
        found
    }

    pub fn fixed(&self, (luau, render, ..): &Rules) -> BTreeMap<u32, Place> {
        let mut found = self.extra_sites();
        let board = &render.headless.boards;
        for (index, key, kind) in [(0, 0x6593ef0, "TextLabel"), (1, 0x6593bf0, "GuiTextButton")] {
            if board[index] != 0
                && let Some(place) = self.text_measure(board, index, kind)
            {
                found.insert(key, place);
            }
        }
        // The two notifications anchor the send routine. Other senders can
        // move, merge or split. Guard every direct call of the same routine.
        if let Some(mut send) = found.remove(&0x942bcd0) {
            let to = send.at;
            let mut calls: Vec<_> = self
                .callers(to)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| self.whole(f).ok())
                .flatten()
                .filter(|i| {
                    i.is_call_near() && i.len() == 5 && i.near_branch_target() == u64::from(to)
                })
                .map(|i| i.ip32())
                .collect();
            calls.sort_unstable();
            calls.dedup();
            if [0x4691e6d, 0x4691fc6]
                .iter()
                .all(|n| found.get(n).is_some_and(|p| calls.contains(&p.at)))
            {
                send.calls = calls;
                found.insert(0x942bcd0, send);
            }
        }
        if let Some(main) = found.get_mut(&0x3ac6ff0) {
            main.fields.clear();
            if let Some(field) = self.script_list(main.at, luau) {
                main.fields.insert(0x28, field);
            }
        }
        // The backend edits a forward jump, and takes the page number from R12.
        let end = found.get(&0xc160cf).map(|p| p.at);
        found.retain(|&site, p| match site {
            0xc160a0 => self.one(p.at).is_ok_and(|i| {
                i.code() == Code::Je_rel32_64
                    && end.is_some_and(|at| {
                        (p.at + 6..i.near_branch_target() as u32).contains(&at)
                            && self.one(at).is_ok_and(|i| i.mnemonic() == Mnemonic::Xor)
                    })
            }),
            0x6606edb => self.pieces(p.at).is_ok_and(|code| {
                code.windows(2).take(35).any(|w| {
                    w[0].mnemonic() == Mnemonic::Sub
                        && w[0].op0_register() == Register::R12
                        && w[0].try_immediate(1).is_ok_and(|n| n == 1)
                        && w[1].mnemonic() == Mnemonic::Jne
                        && w[1].near_branch_target() < u64::from(p.at)
                })
            }),
            0x6593bf0 | 0x6593ef0 | 0x65a17c0 => {
                render.property_calls[0] != 0 && !render.unknown.lock.contains(&0)
            }
            0x4d40350 | 0x4d41eb0 | 0x8899710 => !render.unknown.lock.contains(&0),
            0xa0f5800 => self.view_task(p.at).is_some(),
            _ => true,
        });
        let mut complete = BTreeMap::new();
        for &(name, needs) in GROUPS {
            let missing = |n: &&Need| found.get(&n.site()).is_none_or(|p| !n.fits(self, p));
            if let Some(lost) = needs.iter().find(missing) {
                eprintln!("renium-prep: no {name} fix: site {:x} changed", lost.site());
                continue;
            }
            for n in needs {
                let key = n.site();
                if let Some(mut site) = found.remove(&key) {
                    // Keep only what the backend uses.
                    site.exact = false;
                    if !needs.iter().any(|n| matches!(*n,Hook(s) if s == key)) {
                        site.start = 0;
                    }
                    site.fields.retain(|k, _| {
                        needs
                            .iter()
                            .any(|n| matches!(*n, Field(s, f) if s == key && f == *k))
                    });
                    complete.insert(key, site);
                }
            }
        }
        complete
    }
}
