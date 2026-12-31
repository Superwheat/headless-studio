//! Read Quick Open's Qt constructors using PE unwind ranges, imports and string references.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, imports::Import};

#[derive(Serialize)]
pub(super) struct Spec {
    size: [u32; 2],
    spacing: u32,
    input: u32,
    button: u32,
    keys: [u32; 2],
    find_keys: Option<[u32; 2]>,
    labels: BTreeMap<String, String>,
    actions: BTreeMap<String, Action>,
}

#[derive(Serialize)]
struct Action {
    label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    tip: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    icon: String,
    /// The default shortcut as a Qt key code, 0 for none.
    #[serde(skip_serializing_if = "is_zero")]
    key: u32,
}

fn is_zero(key: &u32) -> bool {
    *key == 0
}

pub(super) fn extract(
    host: &[u8],
    gui: &[u8],
    text: &Text<'_>,
    icons: &mut Icons<'_>,
) -> Result<Spec> {
    let pe = PeFile::from_bytes(host)?;
    let table = pe.exception()?.image();
    let mut imports = HashMap::new();
    for dll in pe.imports()? {
        for (i, sym) in dll.int()?.enumerate() {
            if let Ok(Import::ByName { name, .. }) = sym {
                imports.insert(dll.image().FirstThunk + 8 * i as u32, name.to_str()?);
            }
        }
    }
    let function = |rva: u32| {
        let i = table.partition_point(|f| f.EndAddress <= rva);
        table.get(i).filter(|f| f.BeginAddress <= rva)
    };
    let body = |rva: u32| -> Option<Vec<Instruction>> {
        let f = function(rva)?;
        let bytes = pe
            .derva_slice::<u8>(f.BeginAddress, (f.EndAddress - f.BeginAddress) as usize)
            .ok()?;
        Some(
            Decoder::with_ip(64, bytes, f.BeginAddress.into(), DecoderOptions::NONE)
                .into_iter()
                .collect(),
        )
    };
    let calls = |ins: &Instruction, symbol: &str| {
        ins.mnemonic() == Mnemonic::Call
            && ins.is_ip_rel_memory_operand()
            && imports
                .get(&(ins.ip_rel_memory_address() as u32))
                .is_some_and(|s| s.starts_with(symbol))
    };
    let anchored = |name: &str, callee: &str| {
        text.refs
            .iter()
            .filter(|(_, s)| *s == name)
            .filter_map(|(rva, _)| body(*rva))
            .find(|f| f.iter().any(|i| calls(i, callee)))
            .with_context(|| format!("Quick Open: {name} calling {callee}"))
    };
    // Windows x64 passes the first explicit method argument in RDX, set since the last call.
    let edx = |code: &[Instruction]| {
        code.iter()
            .rev()
            .take_while(|i| i.mnemonic() != Mnemonic::Call)
            .find(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == Register::EDX
                    && i.op1_kind() == OpKind::Immediate32
            })
            .map(Instruction::immediate32)
    };
    let argument = |code: &[Instruction], callee: &str| -> Result<u32> {
        let end = code
            .iter()
            .position(|i| calls(i, callee))
            .context("missing Qt method")?;
        edx(&code[..end]).with_context(|| format!("Quick Open: {callee} argument"))
    };
    // QKeySequence::keyBindings and QKeySequence(StandardKey) read Qt's platform table,
    // QPlatformThemePrivate::keyBindings: {StandardKey, priority, key, platforms} rows. On
    // Windows (KB_Win, bit 0) a priority row is prepended, any other appended; the first counts.
    let exports: HashMap<_, _> = crate::pe::exports(gui)?.into_iter().collect();
    let export = |name: &str| {
        exports
            .get(name)
            .copied()
            .context(format!("Qt5Gui lacks {name}"))
    };
    let qt = PeFile::from_bytes(gui)?;
    let count = *qt.derva::<u32>(export("?numberOfKeyBindings@QPlatformThemePrivate@@2IB")?)?;
    let rows = qt.derva_slice::<u32>(
        export("?keyBindings@QPlatformThemePrivate@@2QBUQKeyBinding@@B")?,
        4 * count as usize,
    )?;
    let standard = |key: u32| {
        (rows.as_chunks::<4>().0.iter())
            .filter(|r| r[0] == key && r[3] & 1 != 0)
            .fold(None, |first, r| {
                (r[1] as u8 != 0 || first.is_none())
                    .then_some(r[2])
                    .or(first)
            })
    };
    // The keys an action's constructor builds, in order: a key code, or a standard key.
    let bound = |code: &[Instruction], n: usize| {
        if calls(&code[n], "??0QKeySequence@@QEAA@HHHH") {
            edx(&code[..n])
        } else if calls(&code[n], "??0QKeySequence@@QEAA@W4StandardKey")
            || calls(&code[n], "?keyBindings@QKeySequence")
        {
            standard(edx(&code[..n])?)
        } else {
            None
        }
    };
    let shortcut = |name| argument(&anchored(name, "??0QKeySequence")?, "??0QKeySequence");
    let controls = anchored(
        "Studio.App.QuickOpenDialog.MatchCase",
        "?setFixedHeight@QWidget",
    )?;
    let ctor = anchored("QuickOpenDialog", "??0QListWidget")?[0].ip() as u32;
    let section = pe
        .section_headers()
        .by_rva(ctor)
        .context("Quick Open code")?;
    // The controller calls the dialog constructor and passes a constant QSize to resize.
    let size = pe
        .get_section_bytes(section)?
        .windows(5)
        .enumerate()
        .find_map(|(i, b)| {
            let ip = section.VirtualAddress + i as u32;
            if b[0] != 0xe8
                || (ip + 5).wrapping_add(u32::from_le_bytes(b[1..].try_into().ok()?)) != ctor
            {
                return None;
            }
            let code = body(ip)?;
            let end = code
                .iter()
                .position(|i| i.ip() > ip as u64 && calls(i, "?resize@QWidget"))?;
            let addr = code[..end]
                .iter()
                .rev()
                .take_while(|i| i.ip() > ip as u64)
                .find(|i| {
                    i.mnemonic() == Mnemonic::Lea
                        && i.op0_register() == Register::RDX
                        && i.is_ip_rel_memory_operand()
                })?;
            pe.derva_slice::<u32>(addr.ip_rel_memory_address() as u32, 2)
                .ok()?
                .try_into()
                .ok()
        })
        .context("Quick Open dialog QSize")?;
    let mut labels: BTreeMap<_, _> = text
        .english
        .iter()
        .filter_map(|(key, value)| {
            Some((
                key.strip_prefix("Studio.App.QuickOpenDialog.")?.to_owned(),
                value.clone(),
            ))
        })
        .collect();
    labels.insert(
        "QuickOpen".into(),
        text.key("Studio.App.RobloxStudioVerbs.QuickOpen")
            .context("Quick Open title")?,
    );
    for key in [
        "MatchCase",
        "RegularExpr",
        "MoreSettings",
        "SpaceAsWildcard",
        "ScriptOnly",
        "FuzzySearch",
        "SearchScriptContent",
        "Actions",
        "Instance",
        "GotoLine",
        "ShowMore",
        "Recent",
        "EmptyScript",
        "GotoLine1",
        "TypeLineNumber2",
        "OpenScriptFirst",
    ] {
        ensure!(labels.contains_key(key), "missing Quick Open label {key}");
    }
    let is_action = |s: &str| {
        s.strip_suffix("Action")
            .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c == '_' || c.is_alphanumeric()))
    };
    // The main-window builder registers several actions in one function. A
    // modifier and key are ORed by a helper before QKeySequence(int). Limit
    // the search to this action's label, before the next registration literal.
    // A later consumer of clearOutputWindowAction, for example, constructs
    // the Copy sequence while building the Output context menu.
    let builder_key = |k: usize| -> Option<u32> {
        if !*text.direct.get(k)? || !text.english(text.refs[k + 1].1) {
            return None;
        }
        let start = text.refs[k + 1].0;
        let end = function(start)?.EndAddress.min(text.refs.get(k + 2)?.0);
        let bytes = pe.derva_slice::<u8>(start, (end - start) as usize).ok()?;
        let mut key = None;
        let mut modifiers = None;
        let mut combined = None;
        for i in Decoder::with_ip(64, bytes, start.into(), DecoderOptions::NONE) {
            if i.mnemonic() == Mnemonic::Mov && i.op1_kind() == OpKind::Immediate32 {
                match i.op0_register() {
                    Register::R8D => key = Some(i.immediate32()),
                    Register::EDX => modifiers = Some(i.immediate32()),
                    _ => {}
                }
            } else if calls(&i, "??0QKeySequence@@QEAA@HHHH") {
                return combined;
            } else if i.mnemonic() == Mnemonic::Call
                && let (Some(key), Some(modifiers)) = (key.take(), modifiers.take())
                && i.op0_kind() == OpKind::NearBranch64
                && (1..0x0200_0000).contains(&key)
                && modifiers & 0x01ff_ffff == 0
            {
                let code = pe
                    .derva_slice::<u8>(i.near_branch_target() as u32, 3)
                    .ok()?;
                let op = Decoder::new(64, code, DecoderOptions::NONE).decode();
                if op.mnemonic() == Mnemonic::Or
                    && op.op0_register() == Register::EDX
                    && op.op1_register() == Register::R8D
                {
                    combined = Some(modifiers | key);
                }
            }
        }
        None
    };
    // Otherwise an action's own constructor names no other action.
    let key = |name: &str| {
        if let Some(key) = text.at[name].iter().copied().find_map(builder_key) {
            return Some(key);
        }
        text.at[name].iter().find_map(|&k| {
            let f = function(text.refs[k].0)?;
            let refs = &text.refs[text.refs.partition_point(|r| r.0 < f.BeginAddress)
                ..text.refs.partition_point(|r| r.0 < f.EndAddress)];
            if refs.iter().any(|r| r.1 != name && is_action(r.1)) {
                return None;
            }
            let code = body(f.BeginAddress)?;
            (0..code.len()).find_map(|n| bound(&code, n))
        })
    };
    // The action provider queries QAction::text, toolTip and icon, including
    // actions registered outside SystemMenu.xml. A null icon occupies a blank cell.
    let mut actions = BTreeMap::new();
    for &name in text.at.keys().filter(|s| is_action(s)) {
        if let Some((label, tip, icon)) = text.action_data(name) {
            let tip = tip.and_then(|key| text.key(key)).unwrap_or_default();
            let icon = icon
                .map(|key| icons.host(key))
                .transpose()?
                .flatten()
                .unwrap_or_default();
            let key = key(name).unwrap_or_default();
            actions.insert(
                name.to_owned(),
                Action {
                    label,
                    tip,
                    icon,
                    key,
                },
            );
        }
    }
    // QuickOpenGroupTitleItemWidget uses a scaled QMovie, not a themed icon.
    icons.files.insert(
        "ui_icons/loading.gif".into(),
        icons.exe.get("/images/loading.gif")?.into_owned(),
    );
    Ok(Spec {
        actions,
        size,
        spacing: argument(&controls, "?setSpacing@QBoxLayout")?,
        input: argument(&controls, "?setFixedHeight@QWidget")?,
        button: argument(&controls, "?setFixedSize@QWidget")?,
        keys: [
            shortcut("Studio.App.RobloxStudioVerbs.QuickOpen")?,
            shortcut("Studio.App.RobloxStudioVerbs.QuickOpenActions")?,
        ],
        find_keys: shortcut("Studio.App.FindAllDialog.FindAll")
            .ok()
            .zip(shortcut("Studio.App.FindAllDialog.ReplaceAll").ok())
            .map(|(find, replace)| [find, replace]),
        labels,
    })
}
