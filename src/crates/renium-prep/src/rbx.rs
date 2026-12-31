//! Script sources and localization tables of a Roblox binary model, and a constant evaluator
//! for their compiled Luau. Nothing runs: each function body is replayed once in instruction
//! order, retaining guard conditions on tables and naming unknown paths and calls. Declarative
//! modules (style sheets, control definitions, constants) thereby reduce to plain data.
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

/// The largest property in the patch and in Studio's built-in plugins is ModuleScript.Source.
/// Its size unpacked, and its bytes in the file.
pub fn largest_chunk(data: &[u8]) -> Result<(usize, &[u8])> {
    let mut chunks = data.get(32..).context("short patch")?;
    let mut largest = (0, &[][..]);
    while let Some(header) = chunks.get(..16) {
        let packed = u32::from_le_bytes(header[4..8].try_into()?) as usize;
        let size = u32::from_le_bytes(header[8..12].try_into()?) as usize;
        let len = if packed == 0 { size } else { packed };
        let body = chunks.get(16..16 + len).context("short chunk")?;
        if header.starts_with(b"PROP") && size > largest.0 {
            largest = (size, body);
        }
        chunks = &chunks[16 + len..];
    }
    Ok(largest)
}

pub fn source_chunk(data: &[u8]) -> Result<Vec<u8>> {
    let (size, packed) = largest_chunk(data)?;
    let mut raw = vec![0; size];
    let n = ruzstd::decoding::FrameDecoder::new()
        .decode_all(packed, &mut raw)
        .map_err(|e| anyhow::anyhow!("patch: {e:?}"))?;
    ensure!(
        n == size && raw.get(4..15) == Some(b"\x06\0\0\0Source\x1d"),
        "not script text"
    );
    Ok(raw)
}

/// Offsets followed by the sorted, nul-terminated bytes. Studio still verifies the originals.
pub fn script_pack(chunks: &[Vec<u8>]) -> Result<Vec<u8>> {
    let mut strings = Vec::new();
    for raw in chunks {
        let mut body = &raw[15..];
        while !body.is_empty() {
            let len =
                u32::from_le_bytes(body.get(..4).context("short length")?.try_into()?) as usize;
            let text = body.get(4..4 + len).context("short script")?;
            if len >= 128 {
                strings.push(text);
            }
            body = &body[4 + len..];
        }
    }
    ensure!(!strings.is_empty(), "no script text");
    strings.sort_unstable();
    strings.dedup();
    let mut bytes = Vec::with_capacity(4 + strings.iter().map(|s| s.len() + 5).sum::<usize>());
    bytes.resize(4 * (strings.len() + 1), 0);
    for (i, text) in strings.into_iter().chain([&[][..]]).enumerate() {
        let offset = u32::try_from(bytes.len())?;
        bytes[i * 4..i * 4 + 4].copy_from_slice(&offset.to_le_bytes());
        if !text.is_empty() {
            bytes.extend_from_slice(text);
            bytes.push(0);
        }
    }
    Ok(bytes)
}

/// Script text shared by the patch and any supplied tools, then the patch's chunk with marks.
pub fn patch_pack(patch: &[u8], tools: impl IntoIterator<Item = Vec<u8>>) -> Result<Vec<u8>> {
    let mut raw = vec![source_chunk(patch)?];
    raw.extend(tools);
    let mut pack = script_pack(&raw)?;
    let marked = marked_chunk(&pack, &raw[0], largest_chunk(patch)?)?;
    pack.extend(marked);
    Ok(pack)
}

/// The patch's chunk again with a mark for each text in the pack, then what tells it from another
/// version's: its two sizes and a sum. `patch/text.rs` in the backend and
/// `mac/headless/view.mm` read all this.
pub fn marked_chunk(pack: &[u8], raw: &[u8], (size, packed): (usize, &[u8])) -> Result<Vec<u8>> {
    let offset = |i: usize| u32::from_le_bytes(pack[4 * i..4 * i + 4].try_into().unwrap()) as usize;
    let texts: Vec<_> = (0..offset(0) / 4 - 1)
        .map(|i| &pack[offset(i)..offset(i + 1) - 1])
        .collect();
    let mut chunk = raw[..15].to_vec();
    let mut body = &raw[15..];
    while !body.is_empty() {
        let len = u32::from_le_bytes(body.get(..4).context("short length")?.try_into()?) as usize;
        let text = body.get(4..4 + len).context("short script")?;
        let mark = (texts.binary_search(&text).ok()).map(|i| format!("renium\0{i:08x}"));
        let text = mark.as_ref().map_or(text, |m| m.as_bytes());
        chunk.extend((text.len() as u32).to_le_bytes());
        chunk.extend(text);
        body = &body[4 + len..];
    }
    let sum = packed.chunks(8).fold(0, |sum: u64, b| {
        let mut word = [0; 8];
        word[..b.len()].copy_from_slice(b);
        (sum ^ u64::from_le_bytes(word))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29)
    });
    chunk.extend((packed.len() as u64 | (size as u64) << 32).to_le_bytes());
    chunk.extend(sum.to_le_bytes());
    Ok(chunk)
}

pub struct Reader<'a>(pub &'a [u8], pub usize);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let bytes = self.0.get(self.1..self.1 + n).context("truncated")?;
        self.1 += n;
        Ok(bytes)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    pub fn blob(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }

    fn var(&mut self) -> Result<usize> {
        let mut value = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            ensure!(shift != 28 || byte < 16, "varint overflow");
            value |= ((byte & 0x7f) as usize) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        bail!("varint overflow")
    }

    /// Byte-interleaved big-endian zigzag deltas.
    pub fn referents(&mut self, n: usize) -> Result<Vec<i32>> {
        let b = self.take(4 * n)?;
        let mut acc = 0i32;
        Ok((0..n)
            .map(|i| {
                let v = u32::from_be_bytes([b[i], b[n + i], b[2 * n + i], b[3 * n + i]]);
                acc = acc.wrapping_add((v >> 1) as i32 ^ -((v & 1) as i32));
                acc
            })
            .collect())
    }
}

/// `Source` (text or bytecode) and `Contents` of every instance, keyed by `/`-joined names.
pub fn strings(data: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    strings_with_value(data, None, &mut Unpacker::default())
}

/// Keeps its memory from one model to the next: new memory for each of Studio's plugins is gigabytes that
/// Windows has to clear and hand out.
#[derive(Default)]
pub struct Unpacker {
    decoder: ruzstd::decoding::FrameDecoder,
    raw: Vec<u8>,
}

/// Defaults and rollout versions from the editor plugins' startup modules.
#[derive(Default, serde::Serialize)]
pub struct PluginFlags {
    #[serde(flatten)]
    edit: FlagSet,
    test: FlagSet,
    // Kept separately so starting Studio never loads the Assistant manuals.
    #[serde(skip)]
    pub skills: BTreeMap<String, String>,
}

#[derive(Default, serde::Serialize)]
struct FlagSet {
    defaults: BTreeMap<String, serde_json::Value>,
    versions: BTreeMap<String, u32>,
}

// In Studio 751, Run and Solo expose only these panels' declarations.
// The footer and generator also declare settings exclusive to Edit.
fn test_setting(plugin: &str, key: &str) -> bool {
    match plugin {
        "Assistant.rbxm"
        | "AttenuationCurveEditor.rbxm"
        | "AudioActivityMonitor.rbxm"
        | "AudioEqualizerEditor.rbxm"
        | "AudioViewportVisualizations.rbxm"
        | "CollectionDebugger.rbxm"
        | "ControlsEmulator.rbxm"
        | "DirectionalCurveEditor.rbxm"
        | "PerformanceTools.rbxm"
        | "SceneAnalysis.rbxm"
        | "TextDocumentAssetEditor.rbxm" => true,
        "Footer.rbxm" => key == "MCPClientCountAsASetting",
        "Gen3d.rbxm" => matches!(
            key,
            "AssistantGenerateSceneQuality"
                | "AssistantMeshGenImageGenModelOverride"
                | "Gen3dSeedImageCaptureRespectsTransform"
        ),
        _ => false,
    }
}

pub fn plugin_flags(
    path: &str,
    scripts: &BTreeMap<String, Vec<u8>>,
    flags: &mut PluginFlags,
) -> Result<()> {
    let plugin = path.rsplit('/').next().unwrap();
    let startup = match plugin {
        // These plugins do not register their flags in signed-in local Edit.
        "AutomaticRun.rbxm"
        | "CageMeshMigrationTool.rbxm"
        | "DynamicHeadExportTool.rbxm"
        | "InternalAvatarTools.rbxm"
        | "RoduxDevtools.rbxm"
        | "Flipbook.rbxm"
        | "LoginPage.rbxm"
        | "PlaceAnnotations.rbxm" => return Ok(()),
        // Some registrations are in the entry script itself.
        "AlignmentTool.rbxm" => Some("/Bin/loader"),
        "Assistant.rbxm" => Some("/Bin/Common/setup"),
        "Ribbon.rbxm" | "StartPage.rbxm" => Some("/Bin/Asset/asset"),
        "TeamCreateCollaborators.rbxm" => Some("/Bin/Common/flags"),
        _ => None,
    };
    for (name, source) in scripts {
        if plugin == "Assistant.rbxm"
            && let Some((folder, file)) = name
                .rsplit_once("/AssistantSkills/")
                .and_then(|(_, path)| path.split_once('/'))
            && matches!(file, "SKILL" | "SKILL-combined")
            && let Ok(text) = std::str::from_utf8(source)
        {
            // Sorted paths put the combined document after its short form.
            flags.skills.insert(folder.into(), text.into());
        }
        let declarations = matches!(
            name.rsplit('/').next().unwrap(),
            "defineLuaFlags" | "DefineLuaFlags" | "defineFlags"
        );
        if !(declarations || startup.is_some_and(|suffix| name.ends_with(suffix)))
            || name.contains("/Packages/")
            || !source
                .windows(b"DefineFast".len())
                .any(|s| s == b"DefineFast")
        {
            continue;
        }
        load(source)
            .with_context(|| name.clone())?
            .visit_calls(false, |method, args| {
                let [_, V::Str(key), default] = args else {
                    return;
                };
                let test = test_setting(plugin, key);
                let value: serde_json::Value = match (method, default) {
                    ("game:SetFlagVersion", V::Num(n)) => {
                        flags.edit.versions.insert(key.to_string(), *n as u32);
                        if test {
                            flags.test.versions.insert(key.to_string(), *n as u32);
                        }
                        return;
                    }
                    ("game:DefineFastFlag", V::Bool(b)) => (*b).into(),
                    ("game:DefineFastInt", V::Num(n)) => (*n).into(),
                    ("game:DefineFastString", V::Str(s)) => s.as_ref().into(),
                    _ => return,
                };
                if test {
                    flags.test.defaults.insert(key.to_string(), value.clone());
                }
                flags.edit.defaults.insert(key.to_string(), value);
            });
    }
    Ok(())
}

/// Retain Assistant manuals and an optional StringValue alongside the scripts.
pub fn strings_with_value(
    data: &[u8],
    extra: Option<&str>,
    Unpacker { decoder, raw: room }: &mut Unpacker,
) -> Result<BTreeMap<String, Vec<u8>>> {
    ensure!(
        data.starts_with(b"<roblox!") && data.len() >= 32,
        "not a binary model"
    );
    let mut r = Reader(data, 32);
    let (mut classes, mut names, mut values, mut parents) = (
        HashMap::new(),
        HashMap::new(),
        BTreeMap::new(),
        HashMap::new(),
    );
    let mut strings = Vec::new();
    loop {
        let head = r.take(16)?;
        let packed = u32::from_le_bytes(head[4..8].try_into()?) as usize;
        let size = u32::from_le_bytes(head[8..12].try_into()?) as usize;
        let raw = r.take(if packed == 0 { size } else { packed })?;
        let tag = &head[..4];
        if tag == b"END\0" {
            break;
        }
        if !matches!(tag, b"INST" | b"PROP" | b"PRNT") {
            continue;
        }
        let body: &[u8] = if packed == 0 {
            raw
        } else {
            ensure!(
                raw.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]),
                "chunk is not zstd"
            );
            if room.len() < size {
                *room = vec![0; size];
            }
            let body = &mut room[..size];
            let n = decoder
                .decode_all(raw, body)
                .map_err(|e| anyhow::anyhow!("zstd: {e:?}"))?;
            ensure!(n == size, "chunk size mismatch");
            body
        };
        let mut c = Reader(body, 0);
        match tag {
            b"INST" => {
                let class = c.u32()?;
                c.blob()?;
                c.u8()?;
                let n = c.u32()? as usize;
                classes.insert(class, c.referents(n)?);
            }
            b"PROP" => {
                let ids = classes
                    .get(&c.u32()?)
                    .context("property of unknown class")?;
                let name = c.blob()?;
                // Strings, protected strings and bytecode share one encoding.
                if name == b"Value" {
                    if c.u8()? == 1 {
                        for &id in ids {
                            let text = c.blob()?;
                            if extra.is_some() || text.starts_with(b"---\n") {
                                strings.push((id, text.to_vec()));
                            }
                        }
                    }
                } else if matches!(name, b"Name" | b"Source" | b"Contents")
                    && matches!(c.u8()?, 1 | 0x1d)
                {
                    for &id in ids {
                        let value = c.blob()?.to_vec();
                        if name == b"Name" {
                            names.insert(id, String::from_utf8(value)?);
                        } else {
                            values.insert(id, value);
                        }
                    }
                }
            }
            b"PRNT" => {
                c.u8()?;
                let n = c.u32()? as usize;
                let children = c.referents(n)?;
                parents.extend(children.into_iter().zip(c.referents(n)?));
            }
            _ => {}
        }
    }
    let path = |mut id: i32| {
        let mut parts = Vec::new();
        while let Some(name) = names.get(&id).filter(|_| parts.len() < 256) {
            parts.push(name.as_str());
            id = *parents.get(&id).unwrap_or(&-1);
        }
        parts.reverse();
        parts.join("/")
    };
    for (id, value) in strings {
        if extra.is_some_and(|key| path(id) == key)
            || matches!(
                names.get(&id).map(String::as_str),
                Some("SKILL" | "SKILL-combined")
            )
        {
            values.insert(id, value);
        }
    }
    Ok(values.into_iter().map(|(id, v)| (path(id), v)).collect())
}

pub type Table = Rc<RefCell<Tab>>;

#[derive(Clone, Debug, Default)]
pub enum V {
    #[default]
    Nil,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    Tab(Table),
    /// A global, import or field of an unknown value, e.g. `UDim2.fromOffset`.
    Path(Rc<str>),
    /// An unevaluated call: callee path and arguments.
    Call(Rc<str>, Rc<[V]>),
    Guard(String, Rc<V>),
    Closure(usize),
}

/// Fields in first-assignment order, then the array part.
#[derive(Debug, Default)]
pub struct Tab {
    pub fields: Vec<(Rc<str>, V)>,
    pub items: Vec<V>,
    pub when: Vec<String>,
}

impl Tab {
    pub fn get(&self, key: &str) -> Option<&V> {
        self.fields.iter().find(|f| &*f.0 == key).map(|f| &f.1)
    }

    /// `t[n]`: the array part, else a numeric key such as `{ [0] = White }`.
    pub fn index(&self, n: f64) -> Option<&V> {
        let item = (n >= 1. && n.fract() == 0.).then(|| self.items.get(n as usize - 1));
        item.flatten().or_else(|| self.get(&n.to_string()))
    }

    fn set(&mut self, key: Rc<str>, value: V) {
        match self.fields.iter_mut().find(|f| f.0 == key) {
            Some(field) => field.1 = value,
            None => self.fields.push((key, value)),
        }
    }
}

enum K {
    Nil,
    Vector([f32; 3]),
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    Import(u32),
    Closure(usize),
    /// Table template: key constants with optional value constants.
    Shape(Vec<(usize, i32)>),
}

struct Proto {
    code: Vec<u32>,
    k: Vec<K>,
}

pub struct Chunk {
    protos: Vec<Proto>,
    main: usize,
}

/// Opcodes followed by an auxiliary word.
fn has_aux(op: u8) -> bool {
    matches!(op, 7 | 8 | 12 | 15 | 16 | 20 | 27..=32 | 53 | 55 | 58 | 60 | 66 | 74 | 75 | 77..=80 | 83..=85 | 87)
}

/// Opcodes that write register A.
fn writes_a(op: u8) -> bool {
    matches!(op, 2..=7 | 9 | 12 | 13 | 15 | 17 | 19..=21 | 33..=54 | 63 | 64 | 66 | 71 | 72 | 81..=83 | 85 | 87)
}

pub fn load(bytecode: &[u8]) -> Result<Chunk> {
    let mut r = Reader(bytecode, 0);
    let version = r.u8()?;
    // Releases since version 7 prefix every function with its byte length.
    ensure!(version >= 7, "Luau bytecode version {version}");
    r.u8()?;
    let strings = (0..r.var()?)
        .map(|_| {
            let n = r.var()?;
            Ok(String::from_utf8_lossy(r.take(n)?).into())
        })
        .collect::<Result<Vec<Rc<str>>>>()?;
    while r.u8()? != 0 {
        r.var()?;
    }
    let string = |id: usize| {
        strings
            .get(id.wrapping_sub(1))
            .cloned()
            .context("string id")
    };
    let protos: Vec<_> = (0..r.var()?)
        .map(|_| {
            let end = r.var()? + r.1;
            r.take(5)?;
            let types = r.var()?;
            r.take(types)?;
            let code = (0..r.var()?).map(|_| r.u32()).collect::<Result<_>>()?;
            let k = (0..r.var()?)
                .map(|_| {
                    Ok(match r.u8()? {
                        0 => K::Nil,
                        1 => K::Bool(r.u8()? != 0),
                        2 => K::Num(f64::from_le_bytes(r.take(8)?.try_into()?)),
                        3 => K::Str(string(r.var()?)?),
                        4 => K::Import(r.u32()?),
                        5 => K::Shape(
                            (0..r.var()?)
                                .map(|_| Ok((r.var()?, -1)))
                                .collect::<Result<_>>()?,
                        ),
                        6 => K::Closure(r.var()?),
                        7 => {
                            let mut xyz = [0.; 3];
                            for v in &mut xyz {
                                *v = f32::from_bits(r.u32()?);
                            }
                            r.take(4)?;
                            K::Vector(xyz)
                        }
                        8 => K::Shape(
                            (0..r.var()?)
                                .map(|_| Ok((r.var()?, r.u32()? as i32)))
                                .collect::<Result<_>>()?,
                        ),
                        t => bail!("Luau constant type {t}"),
                    })
                })
                .collect::<Result<_>>()?;
            // Child functions, line and debug information are not replayed.
            ensure!(end >= r.1 && end <= bytecode.len(), "function length");
            r.1 = end;
            Ok(Proto { code, k })
        })
        .collect::<Result<_>>()?;
    let main = r.var()?;
    ensure!(main < protos.len(), "invalid main prototype");
    Ok(Chunk { protos, main })
}

impl Proto {
    fn value(&self, i: usize) -> V {
        match self.k.get(i) {
            Some(K::Bool(b)) => V::Bool(*b),
            Some(K::Num(n)) => V::Num(*n),
            Some(K::Vector(v)) => V::Call("Vector3.new".into(), v.map(|c| V::Num(c as f64)).into()),
            Some(K::Str(s)) => V::Str(s.clone()),
            Some(K::Closure(i)) => V::Closure(*i),
            Some(K::Import(id)) => {
                let path = [20, 10, 0][..(id >> 30) as usize]
                    .iter()
                    .map(|shift| self.name((id >> shift) as usize & 1023))
                    .collect::<Vec<_>>();
                V::Path(path.join(".").into())
            }
            _ => V::Nil,
        }
    }

    fn name(&self, i: usize) -> Rc<str> {
        match self.k.get(i) {
            Some(K::Str(s)) => s.clone(),
            _ => "?".into(),
        }
    }

    /// Replay the body once; returns the first returned value.
    fn run(&self, tables: &mut Vec<Table>, on_call: impl FnMut(&V)) -> V {
        self.walk(&[], tables, false, &[], on_call)
    }

    /// Call scans include instructions after conditional early returns.
    /// Branches on a flag named in `flags` follow that value instead of
    /// replaying both arms.
    fn walk(
        &self,
        args: &[V],
        tables: &mut Vec<Table>,
        scan: bool,
        flags: &[(&str, bool)],
        on_call: impl FnMut(&V),
    ) -> V {
        self.walk_bound(args, tables, scan, flags, on_call, None)
    }

    fn walk_bound(
        &self,
        args: &[V],
        tables: &mut Vec<Table>,
        scan: bool,
        flags: &[(&str, bool)],
        mut on_call: impl FnMut(&V),
        mut bindings: Option<(usize, &mut [Vec<V>])>,
    ) -> V {
        // Operands index at most 255 + 255 registers.
        let mut reg = vec![V::Nil; 512];
        reg[..args.len()].clone_from_slice(args);
        let mut top = 0usize;
        let mut branches = Vec::<(std::ops::Range<usize>, String)>::new();
        // Code under conditions the replay cannot decide, and loop bodies: list edits there
        // are left out. An arm closed by a forward JUMP takes its else arm along.
        let mut open = Vec::new();
        let undecided = |pc: usize, end: usize| match self.code.get(end - 1) {
            Some(&j) if j as u8 == 23 && (j >> 16) as i16 > 0 => pc..end + (j >> 16) as usize,
            _ => pc..end,
        };
        // JUMPs that close the taken arm of a decided flag branch.
        let mut follow = Vec::new();
        let mut pc = 0;
        let mut new_table = |tab: Tab| {
            let t = Rc::new(RefCell::new(tab));
            tables.push(t.clone());
            V::Tab(t)
        };
        while let Some(&ins) = self.code.get(pc) {
            let op = ins as u8;
            let (a, b, c) = (
                (ins >> 8) as u8 as usize,
                (ins >> 16) as u8 as usize,
                (ins >> 24) as usize,
            );
            let d = (ins >> 16) as i16;
            let next = pc + 1;
            let aux = has_aux(op).then(|| self.code.get(next).copied().unwrap_or(0));
            pc = next + usize::from(aux.is_some());
            let aux = aux.unwrap_or(0) as usize;
            if matches!(op, 27..=32 | 56 | 59 | 61 | 76..=80) && d > 0 {
                open.push(undecided(pc, next + d as usize));
            }
            let value = match op {
                // `if flag then action else nil` ends with JUMP +1, LOADNIL.
                2 if pc >= 2
                    && self.code[pc - 2] == (23 | (1 << 16))
                    && let Some((_, name)) =
                        branches.iter().rev().find(|(range, _)| range.end == pc - 1)
                    && matches!(&reg[a], V::Call(..)) =>
                {
                    V::Guard(name.clone(), Rc::new(reg[a].clone()))
                }
                2 => V::Nil,
                3 => V::Bool(b != 0),
                4 => V::Num(d as f64),
                5 | 12 => self.value(d as u16 as usize),
                9 => bindings
                    .as_ref()
                    .and_then(|(i, vars)| vars[*i].get(b))
                    .cloned()
                    .unwrap_or_default(),
                66 => self.value(aux),
                6 => reg[b].clone(),
                7 => V::Path(self.name(aux)),
                15 => {
                    let key = self.name(aux);
                    match &reg[b] {
                        V::Tab(t) => t.borrow().get(&key).cloned().unwrap_or_default(),
                        V::Path(p) => V::Path(format!("{p}.{key}").into()),
                        // Foundation's `blendColors(base, over).Color3` keeps its operands.
                        V::Call(f, _) if f.ends_with("blendColors") && &*key == "Color3" => {
                            reg[b].clone()
                        }
                        // A field of a plain function's result, e.g. `ColorSystem.of(x).Primary`.
                        V::Call(f, a) if !f.contains([':', '?']) && &**f != "require" => {
                            V::Call(format!("{f}.{key}").into(), a.clone())
                        }
                        _ => V::Path(key),
                    }
                }
                13 => match (&reg[b], &reg[c & 0xff]) {
                    (V::Tab(t), V::Str(key)) => t.borrow().get(key).cloned().unwrap_or_default(),
                    (V::Tab(t), V::Num(n)) => t.borrow().index(*n).cloned().unwrap_or_default(),
                    (V::Path(p), V::Str(key)) => V::Path(format!("{p}.{key}").into()),
                    // Palette lookups such as `ColorSystem.White[0]`.
                    (V::Path(p), V::Num(n)) => V::Path(format!("{p}[{n}]").into()),
                    // Indexed by a run-time value, as in `Classes.Text.Primary[themeName]`.
                    (V::Path(p), V::Nil | V::Path(_) | V::Call(..)) => {
                        V::Path(format!("{p}[?]").into())
                    }
                    _ => V::Nil,
                },
                17 => match &reg[b] {
                    V::Tab(t) => t.borrow().items.get(c).cloned().unwrap_or_default(),
                    V::Path(p) => V::Path(format!("{p}[{}]", c + 1).into()),
                    _ => V::Nil,
                },
                // ADD..DIV and their K forms, on numbers and fast ints' defaults.
                33..=36 | 39..=42 => {
                    let y = if op < 39 {
                        reg[c].clone()
                    } else {
                        self.value(c)
                    };
                    let num = |v: &V| match v {
                        V::Num(x) => Some(*x),
                        V::Call(f, a) if f.ends_with(":DefineFastInt") => match a.last() {
                            Some(&V::Num(x)) => Some(x),
                            _ => None,
                        },
                        _ => None,
                    };
                    match (num(&reg[b]), num(&y)) {
                        (Some(x), Some(y)) => V::Num(match (op - 33) % 6 {
                            0 => x + y,
                            1 => x - y,
                            2 => x * y,
                            _ => x / y,
                        }),
                        _ => V::Nil,
                    }
                }
                51 => match reg[b] {
                    V::Num(x) => V::Num(-x),
                    _ => V::Nil,
                },
                16 | 14 | 18 => {
                    let key = match op {
                        16 => Some(self.name(aux)),
                        14 => match &reg[c & 0xff] {
                            V::Str(s) | V::Path(s) => Some(s.clone()),
                            V::Num(n) => Some(n.to_string().into()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let V::Tab(t) = &reg[b] {
                        let mut t = t.borrow_mut();
                        match key {
                            Some(key) => t.set(key, reg[a].clone()),
                            None if op == 18 => {
                                let items = &mut t.items;
                                items.resize(items.len().max(c + 1), V::Nil);
                                items[c] = reg[a].clone();
                            }
                            None => {}
                        }
                    }
                    continue;
                }
                // A closure keeps the values it captures, as in `function() return Enum[name] end`.
                19 | 64 => {
                    let captured = || {
                        self.code[pc..]
                            .iter()
                            .take_while(|&&i| i as u8 == 70)
                            .map(|&i| match (i >> 8) as u8 {
                                2 => V::Nil,
                                _ => reg[(i >> 16) as u8 as usize].clone(),
                            })
                    };
                    if op == 19 {
                        V::Call("function".into(), captured().collect())
                    } else {
                        let f = self.value(d as u16 as usize);
                        if let V::Closure(i) = f
                            && let Some((_, vars)) = &mut bindings
                            && let Some(slot) = vars.get_mut(i)
                        {
                            *slot = captured().collect();
                        }
                        f
                    }
                }
                53 => new_table(Tab::default()),
                54 => match self.k.get(d as u16 as usize) {
                    Some(K::Shape(shape)) => new_table(Tab {
                        when: Vec::new(),
                        fields: shape
                            .iter()
                            .map(|&(key, v)| {
                                (
                                    self.name(key),
                                    if v < 0 {
                                        V::Nil
                                    } else {
                                        self.value(v as usize)
                                    },
                                )
                            })
                            .collect(),
                        items: Vec::new(),
                    }),
                    _ => new_table(Tab::default()),
                },
                55 => {
                    let n = if c == 0 { top.saturating_sub(b) } else { c - 1 };
                    if let V::Tab(t) = &reg[a] {
                        let items = &mut t.borrow_mut().items;
                        let at = aux.saturating_sub(1);
                        items.resize(items.len().max(at + n), V::Nil);
                        items[at..at + n].clone_from_slice(&reg[b..b + n]);
                    }
                    continue;
                }
                20 => {
                    reg[a + 1] = reg[b].clone();
                    let receiver = match &reg[b] {
                        V::Path(p) => p.clone(),
                        _ => "?".into(),
                    };
                    V::Path(format!("{receiver}:{}", self.name(aux)).into())
                }
                21 | 87 => {
                    let n = if b == 0 {
                        top.saturating_sub(a + 1)
                    } else {
                        b - 1
                    };
                    let callee = match &reg[a] {
                        V::Path(p) => p.clone(),
                        // A required module called as a function. A getFFlag module is named by
                        // its path; others by `?` and their path, so reads of the result stay
                        // plain paths as for other unknown callees.
                        V::Call(f, args)
                            if &**f == "require" && matches!(args.first(), Some(V::Path(_))) =>
                        {
                            let V::Path(path) = &args[0] else {
                                unreachable!()
                            };
                            if path.contains("getFFlag") {
                                path.clone()
                            } else {
                                format!("?{path}").into()
                            }
                        }
                        _ => "?".into(),
                    };
                    if &*callee == "xpcall" && c == 3 {
                        reg[a + 1] = V::Call(callee.clone(), reg[a + 1..a + 1 + n].into());
                    }
                    // Literal list edits. An insert under an undecided flag is guarded.
                    if let V::Tab(t) = &reg[a + 1]
                        && !open.iter().any(|r| r.contains(&(pc - 1)))
                    {
                        fn text(v: &V) -> Rc<str> {
                            match v {
                                V::Guard(_, v) => text(v),
                                V::Str(s) => s.clone(),
                                _ => "".into(),
                            }
                        }
                        let items = &mut t.borrow_mut().items;
                        match (&*callee, &reg[a + n]) {
                            ("table.sort", _) if n == 1 => items.sort_by_key(text),
                            ("table.insert", V::Str(_) | V::Num(_) | V::Bool(_) | V::Tab(_))
                                if n > 1 =>
                            {
                                let value = branches
                                    .iter()
                                    .filter(|(r, _)| r.contains(&(pc - 1)))
                                    .fold(reg[a + n].clone(), |v, (_, flag)| {
                                        V::Guard(flag.clone(), Rc::new(v))
                                    });
                                match &reg[a + 2] {
                                    V::Num(i) if n == 3 => items.insert(
                                        (*i as usize).saturating_sub(1).min(items.len()),
                                        value,
                                    ),
                                    _ => items.push(value),
                                }
                            }
                            _ => {}
                        }
                    }
                    top = a + 1;
                    // Replay the ordinary CALL after FASTCALL2K. Keep the original
                    // arguments visible to visitors even when the result is known.
                    let args = &reg[a + 1..a + 1 + n];
                    let result = match (&*callee, args) {
                        ("math.max", [V::Num(x), V::Num(y)]) => Some(V::Num(x.max(*y))),
                        _ => None,
                    };
                    let call = V::Call(callee, args.into());
                    on_call(&call);
                    result.unwrap_or(call)
                }
                22 if !scan => return if b == 1 { V::Nil } else { reg[a].clone() },
                23 if follow.contains(&(pc - 1)) => {
                    pc = pc.wrapping_add_signed(d as isize);
                    continue;
                }
                // Track forward JUMPIF[JUMPIFNOT] and the optional jump over
                // an else block. Tables retain the conditions enclosing them.
                25 | 26 if d > 0 => {
                    let end = pc + d as usize;
                    let V::Call(f, args) = &reg[a] else {
                        open.push(undecided(pc, end));
                        continue;
                    };
                    let name = if let Some((_, name)) = f.rsplit_once("getFFlag") {
                        name.to_owned()
                    } else if f.ends_with(":GetEngineFeature")
                        && let Some(V::Str(name)) = args.last()
                    {
                        format!("GetEngineFeature/{name}")
                    } else if f.ends_with("FastFlag")
                        && let Some(V::Str(name)) = args.get(1)
                    {
                        name.to_string()
                    } else if let Some((_, module)) = f.rsplit_once(".Flags.") {
                        // Another flag getter module, named for resolution by the caller.
                        module.to_owned()
                    } else {
                        open.push(undecided(pc, end));
                        continue;
                    };
                    if let Some(&(_, on)) = flags.iter().find(|f| f.0 == name) {
                        if on == (op == 25) {
                            pc = end;
                        } else if self.code.get(end - 1).is_some_and(|&j| j as u8 == 23) {
                            follow.push(end - 1);
                        }
                        continue;
                    }
                    let flag = |neg| {
                        if neg {
                            format!("!{name}")
                        } else {
                            name.clone()
                        }
                    };
                    let enclosing = branches
                        .iter()
                        .filter(|(r, _)| r.contains(&(pc - 1)))
                        .map(|(r, _)| r.end)
                        .min()
                        .unwrap_or(self.code.len());
                    branches.push((pc..end, flag(op == 25)));
                    if let Some(&jump) = self.code.get(end - 1)
                        && jump as u8 == 23
                    {
                        branches.push((
                            end..(end + (jump >> 16) as usize).min(enclosing),
                            flag(op == 26),
                        ));
                    }
                    continue;
                }
                _ if writes_a(op) => V::Nil,
                _ => continue,
            };
            if matches!(op, 53 | 54)
                && let V::Tab(t) = &value
            {
                t.borrow_mut().when.extend(
                    branches
                        .iter()
                        .filter(|(range, _)| range.contains(&(pc - 1)))
                        .map(|(_, flag)| flag.clone()),
                );
            }
            reg[a] = value;
        }
        V::Nil
    }
}

impl Chunk {
    pub fn closure(&self, value: &V) -> Option<V> {
        self.call(value, &[])
    }

    /// Replay a function value with these arguments.
    pub fn call(&self, value: &V, args: &[V]) -> Option<V> {
        let V::Closure(index) = value else {
            return None;
        };
        Some(
            self.protos
                .get(*index)?
                .walk(args, &mut Vec::new(), false, &[], |_| {}),
        )
    }

    pub fn string_after(&self, key: &str) -> Option<String> {
        self.protos.iter().find_map(|p| {
            p.k.windows(2).find_map(|pair| match pair {
                [K::Str(name), K::Str(value)] if &**name == key => Some(value.to_string()),
                _ => None,
            })
        })
    }

    /// `t.<name>.<field> = "<value>"` stores in any body, as (name, value).
    pub fn nested_strings(&self, field: &str) -> Vec<(Rc<str>, Rc<str>)> {
        let mut out = Vec::new();
        for p in &self.protos {
            let (mut keys, mut strings) = (vec![None; 256], vec![None; 256]);
            let mut pc = 0;
            while let Some(&ins) = p.code.get(pc) {
                let (op, a, b) = (
                    ins as u8,
                    (ins >> 8) as u8 as usize,
                    (ins >> 16) as u8 as usize,
                );
                let aux = p.code.get(pc + 1).copied().unwrap_or(0) as usize;
                match op {
                    15 => (keys[a], strings[a]) = (Some(p.name(aux)), None),
                    5 => (keys[a], strings[a]) = (None, Some(p.name((ins >> 16) as usize))),
                    66 => (keys[a], strings[a]) = (None, Some(p.name(aux))),
                    6 => (keys[a], strings[a]) = (keys[b].clone(), strings[b].clone()),
                    16 if *p.name(aux) == *field => {
                        out.extend(keys[b].clone().zip(strings[a].clone()))
                    }
                    _ if writes_a(op) => (keys[a], strings[a]) = (None, None),
                    _ => {}
                }
                pc += 1 + has_aux(op) as usize;
            }
        }
        out
    }

    /// Every string constant, such as the style tags a component passes on.
    pub fn strings(&self) -> impl Iterator<Item = &str> {
        self.protos
            .iter()
            .flat_map(|p| &p.k)
            .filter_map(|k| match k {
                K::Str(s) => Some(&**s),
                _ => None,
            })
    }

    pub fn imports(&self) -> impl Iterator<Item = Rc<str>> {
        self.protos.iter().flat_map(|proto| {
            proto.k.iter().enumerate().filter_map(|(i, k)| {
                if matches!(k, K::Import(_))
                    && let V::Path(path) = proto.value(i)
                {
                    Some(path)
                } else {
                    None
                }
            })
        })
    }

    /// The default of a DefineFastInt call anywhere in the module: in a function returning it
    /// (each drag threshold) or at a module's top (usePageScrolling).
    pub fn fast_int(&self, name: &str) -> Option<u32> {
        let define = |call: &V| match call {
            V::Call(f, args) if f.ends_with(":DefineFastInt") => match &**args {
                [_, V::Str(key), V::Num(n)] if key.as_ref() == name => Some(*n as u32),
                _ => None,
            },
            _ => None,
        };
        self.protos.iter().find_map(|proto| {
            let mut found = None;
            proto.run(&mut Vec::new(), |call| {
                found = found.or_else(|| define(call))
            });
            found
        })
    }

    /// Constant of the ADDK..DIVK stored in `field`. A table constructor may
    /// compute several other fields before it stores this register.
    pub fn k_into(&self, field: &str) -> Option<f64> {
        self.protos.iter().find_map(|proto| {
            let mut code = proto.code.iter();
            let mut constants = [None; 256];
            while let Some(&ins) = code.next() {
                let op = ins as u8;
                let a = (ins >> 8) as u8 as usize;
                let aux = has_aux(op).then(|| code.next()).flatten();
                if let (16, Some(n), Some(&key)) = (op, constants[a], aux)
                    && &*proto.name(key as usize) == field
                {
                    return Some(n);
                }
                if writes_a(op) {
                    constants[a] = if (39..=42).contains(&op)
                        && let V::Num(n) = proto.value((ins >> 24) as usize)
                    {
                        Some(n)
                    } else {
                        None
                    };
                }
            }
            None
        })
    }

    /// Scale applied to a field read, e.g. AddTools' Depth * indent.
    pub fn multiplier(&self, field: &str) -> Option<f64> {
        self.protos.iter().find_map(|proto| {
            let mut code = proto.code.iter();
            while let Some(&get) = code.next() {
                let op = get as u8;
                let key = has_aux(op).then(|| code.next()).flatten();
                if let (15, Some(&key), [mul, ..]) = (op, key, code.as_slice())
                    && &*proto.name(key as usize) == field
                    && *mul as u8 == 41
                    && (get >> 8) as u8 == (*mul >> 16) as u8
                    && let V::Num(n) = proto.value((*mul >> 24) as usize)
                {
                    return Some(n);
                }
            }
            None
        })
    }

    /// A table field initialized by `if condition then <integer> else nil`.
    pub fn optional_integer(&self, field: &str) -> Option<i16> {
        self.protos.iter().find_map(|proto| {
            proto
                .code
                .array_windows::<5>()
                .find_map(|&[load, jump, nil, set, key]| {
                    let reg = load & 0xff00;
                    (load as u8 == 4 // LOADN
                    && jump == (23 | (1 << 16)) // JUMP +1
                    && nil == (2 | reg) // LOADNIL
                    && (set & 0xffff) == (16 | reg) // SETTABLEKS
                    && &*proto.name(key as usize) == field)
                        .then_some((load >> 16) as i16)
                })
        })
    }

    /// Literal loads in instruction order, including both arms of conditionals.
    pub fn numbers(&self) -> Vec<f64> {
        let mut values = Vec::new();
        for proto in &self.protos {
            let mut code = proto.code.iter();
            while let Some(&ins) = code.next() {
                let op = ins as u8;
                let aux = has_aux(op).then(|| code.next()).flatten();
                let d = ins >> 16;
                match op {
                    4 => values.push(d as i16 as f64),
                    5 | 66 => {
                        if let V::Num(n) = proto.value(aux.copied().unwrap_or(d) as usize) {
                            values.push(n);
                        }
                    }
                    _ => {}
                }
            }
        }
        values
    }

    /// The module's return value.
    pub fn eval(&self) -> V {
        self.protos[self.main].run(&mut Vec::new(), |_| {})
    }

    /// The module's return value with these flags decided.
    pub fn eval_with(&self, flags: &[(&str, bool)]) -> V {
        self.protos[self.main].walk(&[], &mut Vec::new(), false, flags, |_| {})
    }

    /// Constructors stored in module locals, including those captured by hooks.
    pub fn calls(&self, callee: &str) -> Vec<V> {
        Self::calls_in(std::slice::from_ref(&self.protos[self.main]), callee, false)
    }

    pub fn all_calls(&self, callee: &str) -> Vec<V> {
        Self::calls_in(&self.protos, callee, true)
    }

    fn calls_in(protos: &[Proto], callee: &str, scan: bool) -> Vec<V> {
        let mut calls = Vec::new();
        for proto in protos {
            proto.walk(&[], &mut Vec::new(), scan, &[], |v| {
                if matches!(v, V::Call(f, _) if &**f == callee) {
                    calls.push(v.clone());
                }
            });
        }
        calls
    }

    pub fn visit_calls(&self, module_only: bool, mut visit: impl FnMut(&str, &[V])) {
        let protos = if module_only {
            std::slice::from_ref(&self.protos[self.main])
        } else {
            &self.protos
        };
        for proto in protos {
            proto.walk(&[], &mut Vec::new(), true, &[], |v| {
                if let V::Call(name, args) = v {
                    visit(name, args)
                }
            });
        }
    }

    /// Every table any function body builds.
    pub fn tables(&self) -> Vec<Table> {
        self.scan_tables(false)
    }

    /// Components can construct their controls after early visibility guards.
    pub fn scan_tables(&self, scan: bool) -> Vec<Table> {
        let mut tables = Vec::new();
        for proto in &self.protos {
            proto.walk(&[], &mut tables, scan, &[], |_| {});
        }
        tables
    }

    /// Replay module-level DUPCLOSURE captures before scanning the components
    /// whose GETUPVALs read them, e.g. DockWidget Size and MinSize.
    pub fn component_tables(&self) -> Vec<Table> {
        let mut vars = vec![Vec::new(); self.protos.len()];
        let mut tables = Vec::new();
        for i in (0..=self.main).rev() {
            self.protos[i].walk_bound(&[], &mut tables, true, &[], |_| {}, Some((i, &mut vars)));
        }
        tables
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_max_only_for_known_numbers() {
        // CALL and CALLFB have the same arguments. Feedback slot 2 would clear r0 as an opcode.
        for mut code in [vec![21], vec![87, 2]] {
            code[0] |= 3 << 16 | 2 << 24; // r0(r1, r2)
            code.push(22 | 2 << 16); // RETURN r0
            let proto = Proto { code, k: vec![] };
            let max = |width| {
                let args = [V::Path("math.max".into()), width, V::Num(270.)];
                proto.walk(&args, &mut Vec::new(), false, &[], |_| {})
            };
            assert!(matches!(max(V::Num(275.)), V::Num(n) if n == 275.));
            assert!(matches!(max(V::Num(260.)), V::Num(n) if n == 270.));
            assert!(matches!(max(V::Nil), V::Call(..)));
        }
    }

    #[test]
    fn replays_a_declarative_module() {
        let ins = |op: u32, a: u32, d: u32| op | a << 8 | d << 16;
        let code = [
            ins(54, 0, 2),           // DUPTABLE r0, {Name = "Home", Size = ?}
            ins(4, 1, 58),           // LOADN r1, 58
            ins(16, 1, 0) | 1 << 24, // SETTABLEKS r1, r0, "Size"
            1,
            ins(22, 0, 2), // RETURN r0
        ];
        let mut b = vec![
            14, 3, 3, 4, b'N', b'a', b'm', b'e', 4, b'H', b'o', b'm', b'e',
        ];
        b.extend([4, b'S', b'i', b'z', b'e', 0, 1]);
        let mut body = vec![2, 0, 0, 0, 0, 0, code.len() as u8];
        body.extend(code.iter().flat_map(|c| c.to_le_bytes()));
        // k0 "Name", k1 "Size", k2 shape {k0 = k3, k1}, k3 "Home"
        body.extend([4, 3, 1, 3, 3, 8, 2, 0]);
        body.extend(3u32.to_le_bytes());
        body.extend([1]);
        body.extend((-1i32).to_le_bytes());
        body.extend([3, 2]);
        b.push(body.len() as u8);
        b.extend(body);
        b.push(0);
        let mut module = load(&b).unwrap();
        *b.last_mut().unwrap() = 1;
        assert!(load(&b).is_err());
        let V::Tab(t) = module.eval() else {
            panic!("no table")
        };
        let t = t.borrow();
        assert!(matches!(t.get("Name"), Some(V::Str(s)) if &**s == "Home"));
        assert!(matches!(t.get("Size"), Some(V::Num(n)) if *n == 58.));
        // A visibility guard can return nil before the component is constructed.
        module.protos[module.main].code.insert(0, ins(22, 0, 1));
        assert!(matches!(module.eval(), V::Nil));
        assert!(module.tables().is_empty());
        assert_eq!(module.scan_tables(true).len(), 1);
    }
}
