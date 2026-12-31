//! Offline structural evidence from a mapped file. No image loading or process access.
//!
//! Every RVA is derived from the PE structure of the inspected release: section headers,
//! import descriptors, MSVC RTTI object locators, `.pdata` unwind ranges and RIP-relative
//! operands. Nothing is keyed to a particular build.
use aho_corasick::AhoCorasick;
use anyhow::{Context, Result, ensure};
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind};
use pelite::image::{
    IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT, IMAGE_DIRECTORY_ENTRY_EXPORT, IMAGE_DIRECTORY_ENTRY_IMPORT,
    IMAGE_FILE_MACHINE_AMD64, IMAGE_SCN_CNT_INITIALIZED_DATA, IMAGE_SCN_MEM_EXECUTE,
    IMAGE_SCN_MEM_READ, RUNTIME_FUNCTION,
};
use pelite::pe64::{Pe, PeFile, imports::Import};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::Serialize;
use std::collections::{BTreeMap, btree_map::Entry};

const MARKERS: [&str; 10] = [
    "RBXMainWindow",
    "Qtitan",
    "WebView2",
    "D3D11",
    "DXGI",
    "DataModel",
    "RenderView",
    "ChangeHistoryService",
    "LoginManager",
    "TaskScheduler",
];

/// Imports whose individual reference sites are recorded, matched by symbol substring.
const WATCHED: &[&str] = &[
    "CreateWindowEx",
    "ShowWindow",
    "QMainWindow@@QEAA@",
    "QApplication@@QEAA@",
    "D3D11",
    "DXGI",
];

/// Scan granularity. Pages of finished chunks leave the working set.
const LITERAL_CHUNK: usize = 1 << 18;
const VTABLE_CHUNK: usize = 1 << 15;
const RANGE_CHUNK: usize = 1024;
const UNW_FLAG_CHAININFO: u8 = 4;

#[derive(Serialize)]
pub struct Analysis {
    image_base: u64,
    size_of_image: u32,
    entry_point_rva: u32,
    sections: Vec<Section>,
    pub imports: BTreeMap<String, Vec<Symbol>>,
    delay_import_bytes: u32,
    exports: Vec<Export>,
    unwind_ranges: usize,
    /// Executable bytes outside every unwind range, decoded linearly.
    uncovered_code_ranges: usize,
    uncovered_code_bytes: u64,
    import_thunks: usize,
    markers: BTreeMap<&'static str, Evidence>,
}

#[derive(Serialize)]
struct Section {
    name: String,
    rva: u32,
    virtual_bytes: u32,
    file_offset: u32,
    raw_bytes: u32,
    flags: u32,
}

#[derive(Serialize)]
struct Export {
    name: String,
    rva: u32,
}

#[derive(Serialize)]
pub struct Symbol {
    pub name: String,
    iat_rva: u32,
    calls: u32,
    jumps: u32,
    loads: u32,
    /// Relative calls or jumps to a `jmp [rip+slot]` thunk for this import.
    thunk_calls: u32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sites: Vec<Site>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Call,
    Jmp,
    /// `mov reg, [rip+slot]` ahead of a register-indirect call.
    Load,
    Lea,
    /// Relative call or jump to an import thunk.
    Thunk,
}

#[derive(Clone, Copy, Serialize)]
struct Site {
    kind: Kind,
    rva: u32,
    /// Primary function entry after following chained unwind info. Zero for code
    /// outside every unwind range.
    function_rva: u32,
}

#[derive(Default, Serialize)]
struct Evidence {
    literal_references: usize,
    vtables: Vec<Vtable>,
    strings: Vec<Literal>,
}

#[derive(Clone, Serialize)]
struct Vtable {
    type_name: String,
    vtable_rva: u32,
    locator_rva: u32,
    type_descriptor_rva: u32,
    /// Offset of this vftable within the complete object.
    offset: u32,
    /// LEA sites, typically constructors and destructors installing the vftable.
    references: Vec<Site>,
}

#[derive(Clone, Serialize)]
struct Literal {
    rva: u32,
    text: String,
    references: Vec<Site>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Slot(u32),
    Literal(u32),
    Vtable(u32),
}

#[derive(Clone, Copy)]
struct Hit {
    target: Target,
    kind: Kind,
    rva: u32,
    function: u32,
}

struct FoundVtable<'a> {
    mask: u16,
    type_name: &'a str,
    vtable_rva: u32,
    locator_rva: u32,
    type_descriptor_rva: u32,
    offset: u32,
}

/// One imported module and its symbols, from the regular or delay import directory.
pub struct Dependency {
    pub dll: String,
    pub delay: bool,
    pub symbols: Vec<String>,
}

pub fn version(bytes: &[u8]) -> Result<String> {
    let pe = PeFile::from_bytes(bytes)?;
    let info = pe.resources()?.version_info()?;
    // The string resource preserves build numbers larger than a fixed VERSIONINFO word.
    let version = info
        .translation()
        .iter()
        .find_map(|&lang| info.value(lang, "FileVersion"))
        .context("missing FileVersion")?
        .replace(',', ".");
    let fields = version.split('.').map(str::trim).collect::<Vec<_>>();
    ensure!(
        fields.len() == 4 && fields.iter().all(|n| n.parse::<u32>().is_ok()),
        "invalid FileVersion"
    );
    Ok(fields.join("."))
}

fn symbol_name(import: Import<'_>) -> Result<String> {
    Ok(match import {
        Import::ByName { name, .. } => name.to_str()?.to_owned(),
        Import::ByOrdinal { ord } => format!("#{ord}"),
    })
}

/// Regular and delay-load imports of an AMD64 image, in descriptor order.
pub fn dependencies(bytes: &[u8]) -> Result<Vec<Dependency>> {
    let pe = PeFile::from_bytes(bytes)?;
    ensure!(
        pe.file_header().Machine == IMAGE_FILE_MACHINE_AMD64,
        "expected AMD64"
    );
    let mut out = Vec::new();
    if pe
        .data_directory()
        .get(IMAGE_DIRECTORY_ENTRY_IMPORT)
        .is_some_and(|d| d.Size != 0)
    {
        for desc in pe.imports()? {
            out.push(Dependency {
                dll: desc.dll_name()?.to_str()?.to_owned(),
                delay: false,
                symbols: desc
                    .int()?
                    .map(|i| symbol_name(i?))
                    .collect::<Result<_>>()?,
            });
        }
    }
    let Some(dir) = pe
        .data_directory()
        .get(IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT)
        .filter(|d| d.Size != 0)
    else {
        return Ok(out);
    };
    // IMAGE_DELAYLOAD_DESCRIPTOR: attributes, name, module handle, IAT, INT, bound, unload, stamp.
    // Descriptors must lie inside the directory and use RVAs (dlattrRva), not VC6-era VAs.
    for i in 0..dir.Size / 32 {
        let desc = pe.derva::<[u32; 8]>(
            dir.VirtualAddress
                .checked_add(32 * i)
                .context("delay descriptor RVA")?,
        )?;
        if desc[1] == 0 {
            break;
        }
        ensure!(
            desc[0] & 1 != 0,
            "delay-load descriptor {i} is not RVA-based"
        );
        let mut symbols = Vec::new();
        for n in 0.. {
            let thunk = *pe.derva::<u64>(desc[4].checked_add(8 * n).context("delay thunk RVA")?)?;
            if thunk == 0 {
                break;
            }
            symbols.push(if thunk >> 63 != 0 {
                format!("#{}", thunk & 0xffff)
            } else {
                let name = u32::try_from(thunk)?
                    .checked_add(2)
                    .context("import name RVA")?;
                pe.derva_c_str(name)?.to_str()?.to_owned()
            });
        }
        out.push(Dependency {
            dll: pe.derva_c_str(desc[1])?.to_str()?.to_owned(),
            delay: true,
            symbols,
        });
    }
    Ok(out)
}

pub fn exports(bytes: &[u8]) -> Result<Vec<(String, u32)>> {
    let pe = PeFile::from_bytes(bytes)?;
    let Some(dir) = pe
        .data_directory()
        .get(IMAGE_DIRECTORY_ENTRY_EXPORT)
        .filter(|d| d.Size != 0)
    else {
        return Ok(Vec::new());
    };
    // LLD packs these tables without alignment, which Windows accepts.
    let exports = pe.exports()?;
    let image = exports.image();
    (0..image.NumberOfNames)
        .map(|n| {
            let name = pe.derva_copy::<u32>(image.AddressOfNames + 4 * n)?;
            let name = pe.derva_c_str(name)?.to_str()?.to_owned();
            let ordinal = pe.derva_copy::<u16>(image.AddressOfNameOrdinals + 2 * n)?;
            let rva = pe.derva_copy::<u32>(image.AddressOfFunctions + 4 * u32::from(ordinal))?;
            ensure!(
                !(dir.VirtualAddress..dir.VirtualAddress + dir.Size).contains(&rva),
                "{name} is forwarded"
            );
            Ok((name, rva))
        })
        .collect()
}

pub fn inspect(bytes: &[u8]) -> Result<Analysis> {
    let pe = PeFile::from_bytes(bytes)?;
    ensure!(
        pe.file_header().Machine == IMAGE_FILE_MACHINE_AMD64,
        "expected AMD64"
    );
    let header = pe.optional_header();
    let sections = pe
        .section_headers()
        .iter()
        .map(|s| Section {
            name: String::from_utf8_lossy(s.name_bytes()).into_owned(),
            rva: s.VirtualAddress,
            virtual_bytes: s.VirtualSize,
            file_offset: s.PointerToRawData,
            raw_bytes: s.SizeOfRawData,
            flags: s.Characteristics,
        })
        .collect();
    let mut targets = FxHashMap::default();
    let mut symbols = Vec::new();
    let mut by_dll = BTreeMap::<String, Vec<u32>>::new();
    for desc in pe.imports()? {
        let dll = desc.dll_name()?.to_str()?.to_owned();
        let keys = by_dll.entry(dll).or_default();
        for (i, import) in desc.int()?.enumerate() {
            let iat_rva = desc.image().FirstThunk + 8 * i as u32;
            let index = symbols.len() as u32;
            ensure!(
                targets.insert(iat_rva, Target::Slot(index)).is_none(),
                "duplicate import slot"
            );
            symbols.push(Symbol {
                name: symbol_name(import?)?,
                iat_rva,
                calls: 0,
                jumps: 0,
                loads: 0,
                thunk_calls: 0,
                sites: Vec::new(),
            });
            keys.push(index);
        }
    }
    let exports = exports(bytes)?
        .into_iter()
        .map(|(name, rva)| Export { name, rva })
        .collect();
    let search = AhoCorasick::new(MARKERS)?;
    let (vtables, literals) = rayon::join(|| find_vtables(pe), || index_literals(pe, &search));
    let (vtables, literals) = (vtables?, literals?);
    targets.reserve(vtables.len() + literals.len());
    for (i, v) in vtables.iter().enumerate() {
        targets.insert(v.vtable_rva, Target::Vtable(i as u32));
    }
    for (i, &(rva, _)) in literals.iter().enumerate() {
        targets.entry(rva).or_insert(Target::Literal(i as u32));
    }
    let table = pe.exception()?;
    ensure!(
        table.check_sorted(),
        "overlapping or unordered exception ranges"
    );
    let ranges = table.image();
    // Code outside every unwind range holds import thunks and frameless leaf code.
    let gaps = gaps(pe, ranges);
    let uncovered_code_bytes = gaps.iter().map(|&(s, e)| u64::from(e - s)).sum();
    let no_thunks = FxHashMap::default();
    let mut hits = gaps
        .par_chunks(RANGE_CHUNK)
        .map(|chunk| -> Result<Vec<Hit>> {
            let mut hits = Vec::new();
            for &(start, end) in chunk {
                let code = pe.derva_slice(start, (end - start) as usize)?;
                scan(code, start, 0, &targets, &no_thunks, &mut hits);
            }
            Ok(hits)
        })
        .collect::<Result<Vec<_>>>()?
        .concat();
    // `jmp [rip+slot]` thunks; callers reach them with a relative call or jump.
    let thunks: FxHashMap<u32, u32> = hits
        .iter()
        .filter_map(|h| match (h.kind, h.target) {
            (Kind::Jmp, Target::Slot(slot)) => Some((h.rva, slot)),
            _ => None,
        })
        .collect();
    let covered = ranges
        .par_chunks(RANGE_CHUNK)
        .map(|chunk| -> Result<Vec<Hit>> {
            let mut hits = Vec::new();
            for range in chunk {
                let start = range.BeginAddress;
                let code = pe.derva_slice(start, (range.EndAddress - start) as usize)?;
                let function = function_entry(pe, range);
                scan(code, start, function, &targets, &thunks, &mut hits);
            }
            Ok(hits)
        })
        .collect::<Result<Vec<_>>>()?;
    hits.extend(covered.into_iter().flatten());
    hits.sort_unstable_by_key(|h| (h.target, h.rva, h.kind));

    let mut found: Vec<Vtable> = vtables
        .iter()
        .map(|v| Vtable {
            type_name: v.type_name.to_owned(),
            vtable_rva: v.vtable_rva,
            locator_rva: v.locator_rva,
            type_descriptor_rva: v.type_descriptor_rva,
            offset: v.offset,
            references: Vec::new(),
        })
        .collect();
    // Only referenced literals are materialized, in index (RVA) order.
    let mut strings = BTreeMap::<u32, Literal>::new();
    let watched: Vec<bool> = symbols
        .iter()
        .map(|s| WATCHED.iter().any(|w| s.name.contains(w)))
        .collect();
    for hit in hits {
        let site = Site {
            kind: hit.kind,
            rva: hit.rva,
            function_rva: hit.function,
        };
        match hit.target {
            Target::Slot(i) => {
                let symbol = &mut symbols[i as usize];
                match hit.kind {
                    Kind::Call => symbol.calls += 1,
                    Kind::Jmp => symbol.jumps += 1,
                    Kind::Thunk => symbol.thunk_calls += 1,
                    Kind::Load | Kind::Lea => symbol.loads += 1,
                }
                if watched[i as usize] {
                    symbol.sites.push(site);
                }
            }
            Target::Literal(i) => {
                let literal = match strings.entry(i) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => {
                        let rva = literals[i as usize].0;
                        e.insert(Literal {
                            rva,
                            text: pe.derva_c_str(rva)?.to_str()?.to_owned(),
                            references: Vec::new(),
                        })
                    }
                };
                literal.references.push(site);
            }
            Target::Vtable(i) => found[i as usize].references.push(site),
        }
    }

    // Each marker owns its evidence. Types and strings naming several markers repeat.
    let mut markers: BTreeMap<_, Evidence> =
        MARKERS.iter().map(|&m| (m, Evidence::default())).collect();
    let named = |mask: u16| {
        MARKERS
            .iter()
            .enumerate()
            .filter(move |(b, _)| mask >> b & 1 != 0)
    };
    for (v, found) in vtables.iter().zip(found) {
        for (_, m) in named(v.mask) {
            markers.get_mut(m).unwrap().vtables.push(found.clone());
        }
    }
    for (i, literal) in strings {
        let mask = literals[i as usize].1;
        for (_, m) in named(mask) {
            let evidence = markers.get_mut(m).unwrap();
            evidence.literal_references += literal.references.len();
            evidence.strings.push(literal.clone());
        }
    }
    let mut symbols: Vec<_> = symbols.into_iter().map(Some).collect();
    let imports = by_dll
        .into_iter()
        .map(|(dll, keys)| {
            let list = keys
                .into_iter()
                .map(|k| symbols[k as usize].take().unwrap());
            (dll, list.collect())
        })
        .collect();
    Ok(Analysis {
        image_base: header.ImageBase,
        size_of_image: header.SizeOfImage,
        entry_point_rva: header.AddressOfEntryPoint,
        sections,
        imports,
        exports,
        delay_import_bytes: pe
            .data_directory()
            .get(IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT)
            .map_or(0, |d| d.Size),
        unwind_ranges: ranges.len(),
        uncovered_code_ranges: gaps.len(),
        uncovered_code_bytes,
        import_thunks: thunks.len(),
        markers,
    })
}

/// Resolve the primary function of an unwind range through chained or indirect unwind data.
pub(crate) fn function_entry(pe: PeFile<'_>, range: &RUNTIME_FUNCTION) -> u32 {
    let (mut begin, mut unwind) = (range.BeginAddress, range.UnwindData);
    for _ in 0..32 {
        let parent = if unwind & 1 != 0 {
            unwind & !1
        } else {
            let Ok(&[flags, _, codes, _]) = pe.derva::<[u8; 4]>(unwind) else {
                break;
            };
            if flags >> 3 & UNW_FLAG_CHAININFO == 0 {
                break;
            }
            unwind + 4 + 2 * ((u32::from(codes) + 1) & !1)
        };
        let Ok(parent) = pe.derva::<RUNTIME_FUNCTION>(parent) else {
            break;
        };
        (begin, unwind) = (parent.BeginAddress, parent.UnwindData);
    }
    begin
}

fn scan(
    code: &[u8],
    start: u32,
    function: u32,
    targets: &FxHashMap<u32, Target>,
    thunks: &FxHashMap<u32, u32>,
    hits: &mut Vec<Hit>,
) {
    let mut decoder = Decoder::with_ip(64, code, start.into(), DecoderOptions::NONE);
    let mut ins = Instruction::default();
    while decoder.can_decode() {
        decoder.decode_out(&mut ins);
        let mnemonic = ins.mnemonic();
        if matches!(mnemonic, Mnemonic::Call | Mnemonic::Jmp)
            && ins.op0_kind() == OpKind::NearBranch64
        {
            if let Some(&slot) = thunks.get(&(ins.near_branch_target() as u32)) {
                hits.push(Hit {
                    target: Target::Slot(slot),
                    kind: Kind::Thunk,
                    rva: ins.ip() as u32,
                    function,
                });
            }
            continue;
        }
        if !matches!(
            mnemonic,
            Mnemonic::Call | Mnemonic::Jmp | Mnemonic::Mov | Mnemonic::Lea
        ) || !ins.is_ip_rel_memory_operand()
        {
            continue;
        }
        let Ok(rva) = u32::try_from(ins.ip_rel_memory_address()) else {
            continue;
        };
        let Some(&target) = targets.get(&rva) else {
            continue;
        };
        let kind = match (mnemonic, target) {
            (Mnemonic::Call, Target::Slot(_)) => Kind::Call,
            (Mnemonic::Jmp, Target::Slot(_)) => Kind::Jmp,
            (Mnemonic::Mov, Target::Slot(_)) if ins.op0_kind() == OpKind::Register => Kind::Load,
            (Mnemonic::Lea, Target::Literal(_) | Target::Vtable(_)) => Kind::Lea,
            _ => continue,
        };
        hits.push(Hit {
            target,
            kind,
            rva: ins.ip() as u32,
            function,
        });
    }
}

pub(crate) fn code(pe: PeFile<'_>) -> impl Iterator<Item = (u32, &[u8])> {
    pe.section_headers()
        .iter()
        .filter(|s| s.Characteristics & IMAGE_SCN_MEM_EXECUTE != 0)
        .filter_map(move |s| Some((s.VirtualAddress, pe.get_section_bytes(s).ok()?)))
}

pub(crate) fn rel(code: &[u8], at: usize, base: u32, len: usize) -> u32 {
    let disp = i32::from_le_bytes(code[at + len - 4..at + len].try_into().unwrap());
    (base + (at + len) as u32).wrapping_add_signed(disp)
}

/// Executable spans not covered by any unwind range, in RVA order.
fn gaps(pe: PeFile<'_>, ranges: &[RUNTIME_FUNCTION]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    for s in pe
        .section_headers()
        .iter()
        .filter(|s| s.Characteristics & IMAGE_SCN_MEM_EXECUTE != 0)
    {
        let (start, end) = (
            s.VirtualAddress,
            s.VirtualAddress + s.VirtualSize.min(s.SizeOfRawData),
        );
        let first = ranges.partition_point(|r| r.EndAddress <= start);
        let mut cursor = start;
        for r in ranges[first..].iter().take_while(|r| r.BeginAddress < end) {
            if r.BeginAddress > cursor {
                out.push((cursor, r.BeginAddress));
            }
            cursor = cursor.max(r.EndAddress);
        }
        if cursor < end {
            out.push((cursor, end));
        }
    }
    out
}

fn data_sections(pe: PeFile<'_>) -> impl Iterator<Item = &pelite::pe64::headers::SectionHeader> {
    pe.section_headers()
        .iter()
        .filter(|s| s.Characteristics & IMAGE_SCN_CNT_INITIALIZED_DATA != 0 && s.SizeOfRawData != 0)
}

/// Every RVA a LEA may target to read a marker-bearing literal, as (RVA, marker bitmask)
/// sorted by RVA. The literal runs from the RVA to a NUL within 512 bytes and is valid
/// UTF-8. Suffix positions are included because the linker merges a string into the
/// tail of a longer one. Chunks end on a NUL, so no string spans two chunks.
fn index_literals(pe: PeFile<'_>, search: &AhoCorasick) -> Result<Vec<(u32, u16)>> {
    let mut chunks = Vec::new();
    for section in data_sections(pe) {
        let data = pe.derva_slice::<u8>(section.VirtualAddress, section.SizeOfRawData as usize)?;
        let mut at = 0;
        while at < data.len() {
            let mut end = (at + LITERAL_CHUNK).min(data.len());
            end = data[end..]
                .iter()
                .position(|&b| b == 0)
                .map_or(data.len(), |p| end + p + 1);
            chunks.push((section.VirtualAddress + at as u32, &data[at..end]));
            at = end;
        }
    }
    let mut index: Vec<(u32, u16)> = chunks
        .into_par_iter()
        .flat_map_iter(|(base, chunk)| {
            let mut out: Vec<(u32, u16)> = Vec::new();
            let mut done = None;
            for hit in search.find_iter(chunk) {
                let start = chunk[..hit.start()]
                    .iter()
                    .rposition(|&b| b == 0)
                    .map_or(0, |p| p + 1);
                if done == Some(start) {
                    continue;
                }
                done = Some(start);
                let Some(len) = chunk[hit.start()..].iter().position(|&b| b == 0) else {
                    continue;
                };
                let end = hit.start() + len;
                let text = &chunk[start..end];
                // Start of the last occurrence of each marker; a suffix holds a marker
                // exactly when it starts at or before that occurrence.
                let last = MARKERS.map(|m| text.windows(m.len()).rposition(|w| w == m.as_bytes()));
                let ascii = text.is_ascii();
                for p in end.saturating_sub(511).max(start)..end {
                    let mask = (0..MARKERS.len())
                        .filter(|&b| last[b].is_some_and(|at| at >= p - start))
                        .fold(0u16, |mask, b| mask | 1 << b);
                    if mask == 0 {
                        break;
                    }
                    if ascii || std::str::from_utf8(&chunk[p..end]).is_ok() {
                        out.push((base + p as u32, mask));
                    }
                }
            }
            out
        })
        .collect();
    index.sort_unstable_by_key(|&(rva, _)| rva);
    Ok(index)
}

/// MSVC x64 vftable[-1] points to a complete object locator. Require its signature,
/// self RVA, a decorated type name and an executable first slot.
fn find_vtables(pe: PeFile<'_>) -> Result<Vec<FoundVtable<'_>>> {
    const DATA: u32 = IMAGE_SCN_MEM_READ | IMAGE_SCN_CNT_INITIALIZED_DATA;
    let base = pe.optional_header().ImageBase;
    let end = base + u64::from(pe.optional_header().SizeOfImage);
    let rva = |va: u64| (base..end).contains(&va).then(|| (va - base) as u32);
    let executable = |rva: u32| {
        pe.section_headers()
            .by_rva(rva)
            .is_some_and(|s| s.Characteristics & IMAGE_SCN_MEM_EXECUTE != 0)
    };
    let mut found = Vec::new();
    for s in pe
        .section_headers()
        .iter()
        .filter(|s| s.Characteristics & (DATA | IMAGE_SCN_MEM_EXECUTE) == DATA)
    {
        let data = pe.derva_slice::<u8>(s.VirtualAddress, s.SizeOfRawData as usize)?;
        let words = data.as_chunks::<8>().0;
        let section = words
            .par_chunks(VTABLE_CHUNK)
            .enumerate()
            .map(|(c, chunk)| -> Result<Vec<FoundVtable<'_>>> {
                let mut out = Vec::new();
                for i in c * VTABLE_CHUNK..c * VTABLE_CHUNK + chunk.len() {
                    let Some(next) = words.get(i + 1) else {
                        break;
                    };
                    let Some(locator) = rva(u64::from_le_bytes(words[i])) else {
                        continue;
                    };
                    let Some(first) = rva(u64::from_le_bytes(*next)) else {
                        continue;
                    };
                    let Ok(&[1, offset, _, ty, _, this]) = pe.derva::<[u32; 6]>(locator) else {
                        continue;
                    };
                    if this != locator || !executable(first) {
                        continue;
                    }
                    let name = pe
                        .derva_c_str(ty.checked_add(16).context("invalid type RVA")?)?
                        .to_str()?;
                    if !name.starts_with(".?A") {
                        continue;
                    }
                    let mask = MARKERS
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| name.contains(*m))
                        .fold(0u16, |mask, (b, _)| mask | 1 << b);
                    if mask != 0 {
                        out.push(FoundVtable {
                            mask,
                            type_name: name,
                            vtable_rva: s.VirtualAddress + 8 * (i as u32 + 1),
                            locator_rva: locator,
                            type_descriptor_rva: ty,
                            offset,
                        });
                    }
                }
                Ok(out)
            })
            .collect::<Result<Vec<_>>>()?;
        found.extend(section.into_iter().flatten());
    }
    Ok(found)
}
